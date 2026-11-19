//! First-hop proxies: SOCKS5 (RFC 1928/1929) and HTTP CONNECT, both hand-written.
use std::time::Duration;

use base64ct::{Base64, Encoding};
use secrecy::{ExposeSecret, SecretString};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use zeroize::Zeroizing;

use crate::error::{CoreError, Result};
use crate::model::ProxyKind;

/// A proxy with its password already read from the vault.
#[derive(Clone)]
pub struct ResolvedProxy {
    pub kind: ProxyKind,
    pub host: String,
    pub port: u16,
    pub username: Option<String>,
    pub password: Option<SecretString>,
}

// Manual: the password must never reach a log (RS-10).
impl std::fmt::Debug for ResolvedProxy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ResolvedProxy")
            .field("kind", &self.kind)
            .field("host", &self.host)
            .field("port", &self.port)
            .field("username", &self.username)
            .field("password", &self.password.as_ref().map(|_| "<redacted>"))
            .finish()
    }
}

/// HTTP response head limit; a proxy sending more is not one we want to talk to.
const MAX_HEAD: usize = 16 * 1024;

fn err(msg: impl Into<String>) -> CoreError {
    CoreError::Proxy(msg.into())
}

/// Dials the proxy and asks it for a tunnel to `host:port`, all within `timeout`. The
/// proxy resolves `host`. The returned stream carries the tunnel's bytes only.
pub async fn connect(
    p: &ResolvedProxy,
    host: &str,
    port: u16,
    timeout: Duration,
) -> Result<TcpStream> {
    tokio::time::timeout(timeout, async {
        let mut s = TcpStream::connect((p.host.as_str(), p.port))
            .await
            .map_err(|e| err(format!("cannot reach proxy {}:{}: {e}", p.host, p.port)))?;
        s.set_nodelay(true)?;
        match p.kind {
            ProxyKind::Socks5 => socks5(&mut s, p, host, port).await?,
            ProxyKind::Http => http_connect(&mut s, p, host, port).await?,
        }
        Ok(s)
    })
    .await
    .map_err(|_| CoreError::Timeout)?
}

/// Proxy I/O failures say what the proxy was doing, never anything from the credentials.
fn io(what: &'static str) -> impl FnOnce(std::io::Error) -> CoreError {
    move |e| err(format!("proxy connection failed while {what}: {e}"))
}

async fn socks5<S: AsyncRead + AsyncWrite + Unpin>(
    s: &mut S,
    p: &ResolvedProxy,
    host: &str,
    port: u16,
) -> Result<()> {
    let creds = match (&p.username, &p.password) {
        (Some(u), pw) => Some((u.as_str(), pw.as_ref().map_or("", |x| x.expose_secret()))),
        (None, _) => None,
    };
    let hello: &[u8] = if creds.is_some() {
        &[5, 2, 0, 2]
    } else {
        &[5, 1, 0]
    };
    s.write_all(hello).await.map_err(io("greeting"))?;
    let mut r = [0u8; 2];
    s.read_exact(&mut r).await.map_err(io("greeting"))?;
    if r[0] != 5 {
        return Err(err("not a SOCKS5 proxy"));
    }
    match r[1] {
        0 => {}
        2 => {
            let (u, pw) = creds.ok_or_else(|| err("proxy requires a username and password"))?;
            let (ul, pl) = (u8::try_from(u.len()), u8::try_from(pw.len()));
            let (Ok(ul), Ok(pl)) = (ul, pl) else {
                return Err(err("proxy username or password is longer than 255 bytes"));
            };
            if ul == 0 || pl == 0 {
                return Err(err("proxy username and password must not be empty"));
            }
            let mut m = Zeroizing::new(Vec::with_capacity(3 + u.len() + pw.len()));
            m.push(1);
            m.push(ul);
            m.extend_from_slice(u.as_bytes());
            m.push(pl);
            m.extend_from_slice(pw.as_bytes());
            s.write_all(&m).await.map_err(io("authenticating"))?;
            s.read_exact(&mut r).await.map_err(io("authenticating"))?;
            if r[0] != 1 || r[1] != 0 {
                return Err(err("proxy authentication failed"));
            }
        }
        0xFF => return Err(err("proxy accepts none of our authentication methods")),
        m => return Err(err(format!("proxy chose unsupported method {m:#04x}"))),
    }
    let hl = u8::try_from(host.len())
        .ok()
        .filter(|n| *n > 0)
        .ok_or_else(|| err("target host name must be 1 to 255 bytes"))?;
    let mut req = vec![5, 1, 0, 3, hl];
    req.extend_from_slice(host.as_bytes());
    req.extend_from_slice(&port.to_be_bytes());
    s.write_all(&req)
        .await
        .map_err(io("requesting the tunnel"))?;
    let mut h = [0u8; 4];
    s.read_exact(&mut h)
        .await
        .map_err(io("requesting the tunnel"))?;
    if h[0] != 5 {
        return Err(err("malformed SOCKS5 reply"));
    }
    if h[1] != 0 {
        let why = match h[1] {
            1 => "general failure",
            2 => "connection not allowed by ruleset",
            3 => "network unreachable",
            4 => "host unreachable",
            5 => "connection refused",
            6 => "TTL expired",
            7 => "command not supported",
            8 => "address type not supported",
            _ => "unknown failure",
        };
        return Err(err(format!(
            "proxy refused the tunnel to {host}:{port}: {why}"
        )));
    }
    // Drain the bound address so the next byte is the tunnel's.
    let rest = match h[3] {
        1 => 4,
        4 => 16,
        3 => {
            let mut n = [0u8; 1];
            s.read_exact(&mut n)
                .await
                .map_err(io("reading the reply"))?;
            usize::from(n[0])
        }
        _ => return Err(err("malformed SOCKS5 reply")),
    };
    let mut buf = [0u8; 255 + 2];
    s.read_exact(&mut buf[..rest + 2])
        .await
        .map_err(io("reading the reply"))?;
    Ok(())
}

async fn http_connect<S: AsyncRead + AsyncWrite + Unpin>(
    s: &mut S,
    p: &ResolvedProxy,
    host: &str,
    port: u16,
) -> Result<()> {
    // The target goes into a request line and a Host header verbatim.
    if host.is_empty() || host.bytes().any(|b| b.is_ascii_control() || b == b' ') {
        return Err(err("target host name has forbidden characters"));
    }
    let authority = if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    };
    // The credential only ever sits in `Zeroizing` buffers sized up front: a reallocation or a
    // `format!` temporary would leave a copy in freed memory.
    let b64 = match &p.username {
        None => None,
        Some(u) if u.contains(':') => return Err(err("proxy username must not contain a colon")),
        Some(u) => {
            let pw = p.password.as_ref().map_or("", |x| x.expose_secret());
            let mut raw = Zeroizing::new(Vec::with_capacity(u.len() + 1 + pw.len()));
            raw.extend_from_slice(u.as_bytes());
            raw.push(b':');
            raw.extend_from_slice(pw.as_bytes());
            let mut enc = Zeroizing::new(vec![0u8; 4 * raw.len().div_ceil(3)]);
            Base64::encode(&raw, &mut enc).map_err(|_| err("proxy credentials too long"))?;
            Some(enc)
        }
    };
    let mut req = Zeroizing::new(String::with_capacity(
        2 * authority.len() + 64 + b64.as_ref().map_or(0, |e| e.len() + 32),
    ));
    req.push_str("CONNECT ");
    req.push_str(&authority);
    req.push_str(" HTTP/1.1\r\nHost: ");
    req.push_str(&authority);
    req.push_str("\r\n");
    if let Some(enc) = &b64 {
        req.push_str("Proxy-Authorization: Basic ");
        // Base64 output is ASCII.
        req.push_str(std::str::from_utf8(enc).map_err(|_| err("proxy credentials not encodable"))?);
        req.push_str("\r\n");
    }
    req.push_str("\r\n");
    s.write_all(req.as_bytes())
        .await
        .map_err(io("requesting the tunnel"))?;
    // One byte at a time: the SSH server's banner may follow the blank line at once.
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        if head.len() >= MAX_HEAD {
            return Err(err("proxy response headers too large"));
        }
        let mut b = [0u8; 1];
        s.read_exact(&mut b)
            .await
            .map_err(io("reading the reply"))?;
        head.push(b[0]);
    }
    let line = head.split(|b| *b == b'\n').next().unwrap_or_default();
    let line = String::from_utf8_lossy(line);
    let line = line.trim_end();
    let ok = line
        .strip_prefix("HTTP/1.")
        .and_then(|r| r.get(1..))
        .map(str::trim_start)
        .is_some_and(|r| {
            r.starts_with('2')
                && r.as_bytes()
                    .get(..3)
                    .is_some_and(|c| c.iter().all(u8::is_ascii_digit))
        });
    if !ok {
        let shown: String = line.chars().filter(|c| !c.is_control()).take(120).collect();
        return Err(err(format!("proxy refused the tunnel: {shown}")));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    const T: Duration = Duration::from_secs(5);

    fn proxy(kind: ProxyKind, port: u16, creds: Option<(&str, &str)>) -> ResolvedProxy {
        ResolvedProxy {
            kind,
            host: "127.0.0.1".into(),
            port,
            username: creds.map(|c| c.0.into()),
            password: creds.map(|c| SecretString::from(c.1.to_string())),
        }
    }

    async fn serve<F, Fut>(f: F) -> u16
    where
        F: FnOnce(TcpStream) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = ()> + Send,
    {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (s, _) = l.accept().await.unwrap();
            f(s).await;
        });
        port
    }

    async fn read_n(s: &mut TcpStream, n: usize) -> Vec<u8> {
        let mut b = vec![0; n];
        s.read_exact(&mut b).await.unwrap();
        b
    }

    /// Fake SOCKS5 server: picks `method`, checks credentials when it is 2, then expects a
    /// DOMAINNAME request for `want_host`, answers `rep`, and then echoes one byte as proof.
    async fn socks(mut s: TcpStream, method: u8, creds: Option<(&str, &str)>, rep: u8) {
        let h = read_n(&mut s, 2).await;
        assert_eq!(h[0], 5);
        read_n(&mut s, h[1] as usize).await;
        s.write_all(&[5, method]).await.unwrap();
        if method == 2 {
            let v = read_n(&mut s, 2).await;
            assert_eq!(v[0], 1);
            let user = read_n(&mut s, v[1] as usize).await;
            let pl = read_n(&mut s, 1).await[0] as usize;
            let pass = read_n(&mut s, pl).await;
            let ok = creds.is_some_and(|(u, p)| u.as_bytes() == user && p.as_bytes() == pass);
            s.write_all(&[1, if ok { 0 } else { 1 }]).await.unwrap();
            if !ok {
                return;
            }
        }
        let r = read_n(&mut s, 5).await;
        assert_eq!(&r[..4], &[5, 1, 0, 3], "CONNECT by domain name");
        let host = read_n(&mut s, r[4] as usize).await;
        assert_eq!(host, b"target.internal");
        assert_eq!(read_n(&mut s, 2).await, 22u16.to_be_bytes());
        s.write_all(&[5, rep, 0, 1, 10, 0, 0, 1, 0x12, 0x34])
            .await
            .unwrap();
        if rep == 0 {
            s.write_all(b"X").await.unwrap();
        }
    }

    #[tokio::test]
    async fn socks5_noauth_handshake() {
        let port = serve(|s| socks(s, 0, None, 0)).await;
        let mut s = connect(
            &proxy(ProxyKind::Socks5, port, None),
            "target.internal",
            22,
            T,
        )
        .await
        .unwrap();
        // The bound address was consumed; the next byte is the tunnel's.
        assert_eq!(read_n(&mut s, 1).await, b"X");
    }

    #[tokio::test]
    async fn socks5_userpass_handshake() {
        let c = Some(("me", "hunter2"));
        let port = serve(move |s| socks(s, 2, c, 0)).await;
        let mut s = connect(&proxy(ProxyKind::Socks5, port, c), "target.internal", 22, T)
            .await
            .unwrap();
        assert_eq!(read_n(&mut s, 1).await, b"X");
    }

    #[tokio::test]
    async fn socks5_rejects_auth_failure() {
        let port = serve(|s| socks(s, 2, Some(("me", "right")), 0)).await;
        let e = connect(
            &proxy(ProxyKind::Socks5, port, Some(("me", "s3cretwrong"))),
            "target.internal",
            22,
            T,
        )
        .await
        .unwrap_err();
        assert!(matches!(e, CoreError::Proxy(_)), "{e}");
        assert!(e.to_string().contains("authentication"), "{e}");
        assert!(!e.to_string().contains("s3cretwrong"));
    }

    #[tokio::test]
    async fn socks5_refused_reply_is_error() {
        let port = serve(|s| socks(s, 0, None, 5)).await;
        let e = connect(
            &proxy(ProxyKind::Socks5, port, None),
            "target.internal",
            22,
            T,
        )
        .await
        .unwrap_err();
        assert!(e.to_string().contains("refused"), "{e}");
    }

    /// Fake HTTP proxy: reads the request head, sends it back through `tx`, then answers `reply`.
    async fn http(
        mut s: TcpStream,
        reply: Vec<u8>,
        tx: tokio::sync::oneshot::Sender<String>,
    ) -> TcpStream {
        let mut req = vec![];
        while !req.ends_with(b"\r\n\r\n") {
            req.push(read_n(&mut s, 1).await[0]);
        }
        tx.send(String::from_utf8(req).unwrap()).unwrap();
        s.write_all(&reply).await.unwrap();
        s
    }

    #[tokio::test]
    async fn http_connect_sends_basic_auth_and_stops_at_headers() {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let port = serve(|s| async move {
            let _s = http(
                s,
                b"HTTP/1.1 200 Connection established\r\nX: y\r\n\r\nSSH-2.0-x".to_vec(),
                tx,
            )
            .await;
            tokio::time::sleep(Duration::from_millis(200)).await;
        })
        .await;
        let mut s = connect(
            &proxy(ProxyKind::Http, port, Some(("me", "hunter2"))),
            "target.internal",
            22,
            T,
        )
        .await
        .unwrap();
        let req = rx.await.unwrap();
        assert!(
            req.starts_with("CONNECT target.internal:22 HTTP/1.1\r\n"),
            "{req}"
        );
        // base64("me:hunter2")
        assert!(
            req.contains("Proxy-Authorization: Basic bWU6aHVudGVyMg==\r\n"),
            "{req}"
        );
        // Nothing past the blank line was consumed: it belongs to the tunnel.
        assert_eq!(read_n(&mut s, 9).await, b"SSH-2.0-x");
    }

    #[tokio::test]
    async fn http_connect_407_is_error() {
        let (tx, _rx) = tokio::sync::oneshot::channel();
        let port = serve(|s| async move {
            let _s = http(
                s,
                b"HTTP/1.1 407 Proxy Authentication Required\r\n\r\n".to_vec(),
                tx,
            )
            .await;
        })
        .await;
        let e = connect(
            &proxy(ProxyKind::Http, port, Some(("me", "s3cretpw"))),
            "target.internal",
            22,
            T,
        )
        .await
        .unwrap_err();
        assert!(matches!(e, CoreError::Proxy(_)));
        assert!(
            e.to_string().contains("407 Proxy Authentication Required"),
            "{e}"
        );
        assert!(!e.to_string().contains("s3cretpw"));
    }

    #[tokio::test]
    async fn http_connect_header_limit() {
        let (tx, _rx) = tokio::sync::oneshot::channel();
        let port = serve(|s| async move {
            let mut s = http(s, b"HTTP/1.1 200 OK\r\n".to_vec(), tx).await;
            // Never ends the head: the client must give up at its limit.
            let junk = [b'a'; 1024];
            for _ in 0..64 {
                if s.write_all(&junk).await.is_err() {
                    break;
                }
            }
        })
        .await;
        let e = connect(
            &proxy(ProxyKind::Http, port, None),
            "target.internal",
            22,
            T,
        )
        .await
        .unwrap_err();
        assert!(e.to_string().contains("too large"), "{e}");
    }

    #[tokio::test]
    async fn silent_proxy_times_out() {
        let port = serve(|s| async move {
            let _s = s;
            tokio::time::sleep(Duration::from_secs(2)).await
        })
        .await;
        let e = connect(
            &proxy(ProxyKind::Http, port, None),
            "target.internal",
            22,
            Duration::from_millis(100),
        )
        .await
        .unwrap_err();
        assert!(matches!(e, CoreError::Timeout), "{e}");
    }

    #[tokio::test]
    async fn colon_in_basic_username_is_refused() {
        let e = connect(
            &proxy(ProxyKind::Http, 1, Some(("a:b", "pw"))),
            "target.internal",
            22,
            T,
        )
        .await
        .unwrap_err();
        assert!(matches!(e, CoreError::Proxy(_)), "{e}");
    }

    #[tokio::test]
    async fn header_injection_in_target_is_refused() {
        let e = connect(&proxy(ProxyKind::Http, 1, None), "a\r\nX: y", 22, T)
            .await
            .unwrap_err();
        assert!(matches!(e, CoreError::Proxy(_)), "{e}");
    }
}
