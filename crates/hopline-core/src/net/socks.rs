//! SOCKS5 server side (RFC 1928 subset): no authentication, CONNECT only.
use std::future::Future;
use std::io;
use std::net::{Ipv4Addr, Ipv6Addr};

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

/// Negotiates with the client on `s`, then asks `connect(host, port)` to open the target.
/// `Ok(Some(t))` means the success reply was sent and `t` is what `connect` opened; `Ok(None)`
/// means the client was refused (the matching reply was sent).
pub async fn serve<S, T, F, Fut>(s: &mut S, connect: F) -> io::Result<Option<T>>
where
    S: AsyncRead + AsyncWrite + Unpin,
    F: FnOnce(String, u16) -> Fut,
    Fut: Future<Output = Result<T, ()>>,
{
    // Greeting: VER NMETHODS METHODS (at most 255 bytes, read exactly).
    let mut head = [0u8; 2];
    s.read_exact(&mut head).await?;
    if head[0] != 5 {
        return Err(io::Error::other("not a SOCKS5 client"));
    }
    let mut methods = vec![0u8; head[1] as usize];
    s.read_exact(&mut methods).await?;
    if !methods.contains(&0) {
        s.write_all(&[5, 0xff]).await?;
        return Ok(None);
    }
    s.write_all(&[5, 0]).await?;

    let mut req = [0u8; 4];
    s.read_exact(&mut req).await?;
    if req[0] != 5 {
        return Err(io::Error::other("bad SOCKS5 request"));
    }
    if req[1] != 1 {
        return refuse(s, 7).await;
    }
    let host = match req[3] {
        1 => {
            let mut a = [0u8; 4];
            s.read_exact(&mut a).await?;
            Ipv4Addr::from(a).to_string()
        }
        4 => {
            let mut a = [0u8; 16];
            s.read_exact(&mut a).await?;
            Ipv6Addr::from(a).to_string()
        }
        3 => {
            let mut n = [0u8; 1];
            s.read_exact(&mut n).await?;
            let mut name = vec![0u8; n[0] as usize];
            s.read_exact(&mut name).await?;
            match String::from_utf8(name) {
                Ok(h) if !h.is_empty() => h,
                _ => return refuse(s, 1).await,
            }
        }
        _ => return refuse(s, 8).await,
    };
    let mut port = [0u8; 2];
    s.read_exact(&mut port).await?;
    match connect(host, u16::from_be_bytes(port)).await {
        Ok(t) => {
            s.write_all(&reply(0)).await?;
            Ok(Some(t))
        }
        Err(()) => refuse(s, 5).await,
    }
}

/// Reply with bound address 0.0.0.0:0, which clients ignore for CONNECT.
fn reply(code: u8) -> [u8; 10] {
    [5, code, 0, 1, 0, 0, 0, 0, 0, 0]
}

async fn refuse<S: AsyncWrite + Unpin, T>(s: &mut S, code: u8) -> io::Result<Option<T>> {
    s.write_all(&reply(code)).await?;
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// Runs `serve` against `script` bytes from the client; returns what the server sent back
    /// and what `connect` was asked for.
    async fn run(script: &[u8], ok: bool) -> (Vec<u8>, Option<(String, u16)>, bool) {
        let (mut c, mut s) = tokio::io::duplex(4096);
        c.write_all(script).await.unwrap();
        let asked = std::sync::Mutex::new(None);
        let r = serve(&mut s, |h, p| {
            *asked.lock().unwrap() = Some((h, p));
            async move {
                if ok {
                    Ok(())
                } else {
                    Err(())
                }
            }
        })
        .await;
        let opened = matches!(r, Ok(Some(())));
        drop(s);
        let mut out = vec![];
        c.read_to_end(&mut out).await.unwrap();
        (out, asked.into_inner().unwrap(), opened)
    }

    const HELLO: &[u8] = &[5, 1, 0];

    #[tokio::test]
    async fn connect_domain_succeeds() {
        let mut req = HELLO.to_vec();
        req.extend([5, 1, 0, 3, 7]);
        req.extend(b"example");
        req.extend(443u16.to_be_bytes());
        let (out, asked, opened) = run(&req, true).await;
        assert_eq!(out, [5, 0, 5, 0, 0, 1, 0, 0, 0, 0, 0, 0]);
        assert_eq!(asked, Some(("example".into(), 443)));
        assert!(opened);
    }

    #[tokio::test]
    async fn connect_ipv4_and_ipv6() {
        let mut req = HELLO.to_vec();
        req.extend([5, 1, 0, 1, 10, 0, 0, 7, 0, 80]);
        let (_, asked, _) = run(&req, true).await;
        assert_eq!(asked, Some(("10.0.0.7".into(), 80)));
        let mut req = HELLO.to_vec();
        req.extend([5, 1, 0, 4]);
        req.extend([0u8; 15]);
        req.extend([1, 0, 22]);
        let (_, asked, _) = run(&req, true).await;
        assert_eq!(asked, Some(("::1".into(), 22)));
    }

    #[tokio::test]
    async fn refused_target_replies_connection_refused() {
        let mut req = HELLO.to_vec();
        req.extend([5, 1, 0, 1, 10, 0, 0, 7, 0, 80]);
        let (out, _, opened) = run(&req, false).await;
        assert_eq!(&out[2..4], [5, 5]);
        assert!(!opened);
    }

    #[tokio::test]
    async fn socks_rejects_bind_and_udp() {
        for cmd in [2u8, 3] {
            let mut req = HELLO.to_vec();
            req.extend([5, cmd, 0, 1, 10, 0, 0, 7, 0, 80]);
            let (out, asked, opened) = run(&req, true).await;
            assert_eq!(&out[2..4], [5, 7], "cmd {cmd}");
            assert!(asked.is_none() && !opened);
        }
    }

    #[tokio::test]
    async fn no_acceptable_method_and_bad_version() {
        // Only username/password offered.
        let (out, asked, _) = run(&[5, 1, 2], true).await;
        assert_eq!(out, [5, 0xff]);
        assert!(asked.is_none());
        // SOCKS4 client.
        let (out, _, _) = run(&[4, 1, 0, 80, 1, 2, 3, 4, 0], true).await;
        assert!(out.is_empty());
    }

    #[tokio::test]
    async fn unknown_address_type_replies_8() {
        let mut req = HELLO.to_vec();
        req.extend([5, 1, 0, 9, 0, 0]);
        let (out, _, _) = run(&req, true).await;
        assert_eq!(&out[2..4], [5, 8]);
    }
}
