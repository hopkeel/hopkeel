//! The nearby channel (M3-R21): one TCP connection, authenticated by SPAKE2 over the one-time
//! code's key, with key confirmation in both directions before any payload, then one
//! ChaCha20-Poly1305 message each way (a key per direction, so nonce 0 is used once per key).
//!
//! Wire: every message is a frame, a 4-byte big-endian length then that many bytes. The dialer
//! sends its SPAKE2 message, the listener its own; the dialer sends its confirmation, the listener
//! checks it (a wrong code stops here: nothing more is read) and sends its own; then the dialer
//! sends the sealed payload and the listener answers with a sealed response. Every read has a
//! cap (checked before allocating) and a deadline.
use std::io::{ErrorKind, Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};
use hmac::{Hmac, Mac};
use sha2::Sha256;
use spake2::{Ed25519Group, Identity, Spake2};
use zeroize::Zeroizing;

use super::Password;

type HmacSha256 = Hmac<Sha256>;

const DIALER: &[u8] = b"hopkeel nearby dialer v1";
const LISTENER: &[u8] = b"hopkeel nearby listener v1";
/// A SPAKE2 (Ed25519) message: a side byte and a point.
const SPAKE_LEN: usize = 33;
const CONFIRM_LEN: usize = 32;
/// The largest payload: a request ref's name and its bytes (`sync::MAX_REF_BYTES`), with room.
pub const MAX_PAYLOAD: usize = (64 << 10) + 1024;
/// AEAD tag.
const TAG: usize = 16;

/// How long one connection may take, start to end.
#[cfg(not(test))]
pub(super) const CONN_DEADLINE: Duration = Duration::from_secs(20);
#[cfg(test)]
pub(super) const CONN_DEADLINE: Duration = Duration::from_millis(1500);

/// Why a connection ended without an exchange.
#[derive(Debug)]
pub(super) enum Fail {
    /// Key confirmation failed: the other side has another code (or is guessing).
    WrongCode,
    /// A peer that stalled past the deadline.
    Timeout,
    /// Oversized, malformed, refused, or the connection dropped.
    Broken(String),
}

impl From<std::io::Error> for Fail {
    fn from(e: std::io::Error) -> Self {
        match e.kind() {
            ErrorKind::WouldBlock | ErrorKind::TimedOut => Fail::Timeout,
            _ => Fail::Broken(e.to_string()),
        }
    }
}

struct Conn {
    s: TcpStream,
    deadline: Instant,
}

impl Conn {
    fn new(s: TcpStream) -> Conn {
        Conn {
            s,
            deadline: Instant::now() + CONN_DEADLINE,
        }
    }

    fn left(&self) -> Result<Duration, Fail> {
        let d = self.deadline.saturating_duration_since(Instant::now());
        if d.is_zero() {
            Err(Fail::Timeout)
        } else {
            Ok(d)
        }
    }

    /// Fills `buf`, each read bounded by what is left of the deadline (a byte-at-a-time drip
    /// cannot stretch it).
    fn fill(&mut self, buf: &mut [u8]) -> Result<(), Fail> {
        let mut at = 0;
        while at < buf.len() {
            self.s.set_read_timeout(Some(self.left()?))?;
            match self.s.read(&mut buf[at..]) {
                Ok(0) => return Err(Fail::Broken("connection closed".into())),
                Ok(n) => at += n,
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) => return Err(e.into()),
            }
        }
        Ok(())
    }

    /// One frame of at most `max` bytes: an oversized length is refused before allocating.
    fn read(&mut self, max: usize) -> Result<Vec<u8>, Fail> {
        let mut len = [0u8; 4];
        self.fill(&mut len)?;
        let n = usize::try_from(u32::from_be_bytes(len)).unwrap_or(usize::MAX);
        if n > max {
            return Err(Fail::Broken(format!("a frame over {max} bytes")));
        }
        let mut buf = vec![0u8; n];
        self.fill(&mut buf)?;
        Ok(buf)
    }

    fn read_exact_frame(&mut self, len: usize) -> Result<Vec<u8>, Fail> {
        let b = self.read(len)?;
        if b.len() != len {
            return Err(Fail::Broken("a frame of the wrong size".into()));
        }
        Ok(b)
    }

    fn write(&mut self, body: &[u8]) -> Result<(), Fail> {
        let n = u32::try_from(body.len()).map_err(|_| Fail::Broken("frame too large".into()))?;
        self.s.set_write_timeout(Some(self.left()?))?;
        let mut out = Vec::with_capacity(4 + body.len());
        out.extend_from_slice(&n.to_be_bytes());
        out.extend_from_slice(body);
        self.s.write_all(&out)?;
        Ok(())
    }
}

/// The keys SPAKE2 agreed, split by purpose and direction.
struct Keys {
    dialer_confirm: [u8; CONFIRM_LEN],
    listener_confirm: [u8; CONFIRM_LEN],
    to_listener: Zeroizing<[u8; 32]>,
    to_dialer: Zeroizing<[u8; 32]>,
}

fn prf(key: &[u8], label: &[u8], a: &[u8], b: &[u8]) -> Result<Zeroizing<[u8; 32]>, Fail> {
    let mut m =
        <HmacSha256 as Mac>::new_from_slice(key).map_err(|e| Fail::Broken(e.to_string()))?;
    m.update(label);
    m.update(a);
    m.update(b);
    Ok(Zeroizing::new(m.finalize().into_bytes().into()))
}

fn keys(shared: &[u8], msg_a: &[u8], msg_b: &[u8]) -> Result<Keys, Fail> {
    Ok(Keys {
        dialer_confirm: *prf(shared, b"dialer confirm", msg_a, msg_b)?,
        listener_confirm: *prf(shared, b"listener confirm", msg_a, msg_b)?,
        to_listener: prf(shared, b"to listener", msg_a, msg_b)?,
        to_dialer: prf(shared, b"to dialer", msg_a, msg_b)?,
    })
}

/// Constant-time.
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn seal(key: &[u8; 32], msg: &[u8]) -> Result<Vec<u8>, Fail> {
    ChaCha20Poly1305::new(Key::from_slice(key))
        .encrypt(Nonce::from_slice(&[0u8; 12]), msg)
        .map_err(|_| Fail::Broken("could not seal".into()))
}

fn open(key: &[u8; 32], msg: &[u8]) -> Result<Vec<u8>, Fail> {
    ChaCha20Poly1305::new(Key::from_slice(key))
        .decrypt(Nonce::from_slice(&[0u8; 12]), msg)
        .map_err(|_| Fail::Broken("a sealed message did not open".into()))
}

fn ids() -> (Identity, Identity) {
    (Identity::new(DIALER), Identity::new(LISTENER))
}

/// The dialer's side: sends `payload`, returns the listener's response.
pub(super) fn dial(s: TcpStream, pw: &Password, payload: &[u8]) -> Result<Vec<u8>, Fail> {
    if payload.len() > MAX_PAYLOAD {
        return Err(Fail::Broken("payload too large".into()));
    }
    let mut c = Conn::new(s);
    let (a, b) = ids();
    let (st, msg_a) = Spake2::<Ed25519Group>::start_a(&pw.spake(), &a, &b);
    c.write(&msg_a)?;
    let msg_b = c.read_exact_frame(SPAKE_LEN)?;
    let shared = Zeroizing::new(
        st.finish(&msg_b)
            .map_err(|_| Fail::Broken("bad key exchange message".into()))?,
    );
    let k = keys(&shared, &msg_a, &msg_b)?;
    c.write(&k.dialer_confirm)?;
    let theirs = match c.read_exact_frame(CONFIRM_LEN) {
        Ok(t) => t,
        // The listener drops a wrong code without answering.
        Err(Fail::Broken(_)) => return Err(Fail::WrongCode),
        Err(e) => return Err(e),
    };
    if !same(&theirs, &k.listener_confirm) {
        return Err(Fail::WrongCode);
    }
    c.write(&seal(&k.to_listener, payload)?)?;
    let resp = c.read(MAX_PAYLOAD + TAG)?;
    open(&k.to_dialer, &resp)
}

/// The listener's side of one connection: `handle` sees the payload only once both
/// confirmations passed; its `Some(response)` is sent back, `None` refuses it.
pub(super) fn answer(
    s: TcpStream,
    pw: &Password,
    handle: &mut dyn FnMut(&[u8]) -> Option<Vec<u8>>,
) -> Result<bool, Fail> {
    let mut c = Conn::new(s);
    let (a, b) = ids();
    let msg_a = c.read_exact_frame(SPAKE_LEN)?;
    let (st, msg_b) = Spake2::<Ed25519Group>::start_b(&pw.spake(), &a, &b);
    c.write(&msg_b)?;
    let shared = Zeroizing::new(
        st.finish(&msg_a)
            .map_err(|_| Fail::Broken("bad key exchange message".into()))?,
    );
    let k = keys(&shared, &msg_a, &msg_b)?;
    let theirs = c.read_exact_frame(CONFIRM_LEN)?;
    if !same(&theirs, &k.dialer_confirm) {
        return Err(Fail::WrongCode);
    }
    c.write(&k.listener_confirm)?;
    let sealed = c.read(MAX_PAYLOAD + TAG)?;
    let payload = Zeroizing::new(open(&k.to_listener, &sealed)?);
    match handle(&payload) {
        Some(resp) => {
            c.write(&seal(&k.to_dialer, &resp)?)?;
            Ok(true)
        }
        None => Ok(false),
    }
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;
    use std::thread;

    use super::*;

    fn pw(b: u8) -> Password {
        Password::from_key(super::super::CodeKind::Pairing, &[b; 32])
    }

    fn pair() -> (TcpListener, std::net::SocketAddr) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let a = l.local_addr().unwrap();
        (l, a)
    }

    #[test]
    fn same_code_exchanges_payload_and_response() {
        let (l, addr) = pair();
        let srv = thread::spawn(move || {
            let (s, _) = l.accept().unwrap();
            let mut got = vec![];
            let ok = answer(s, &pw(1), &mut |p| {
                got = p.to_vec();
                Some(b"held".to_vec())
            })
            .unwrap();
            (ok, got)
        });
        let r = dial(TcpStream::connect(addr).unwrap(), &pw(1), b"request bytes").unwrap();
        assert_eq!(r, b"held");
        assert_eq!(srv.join().unwrap(), (true, b"request bytes".to_vec()));
    }

    #[test]
    fn wrong_code_fails_key_confirmation_and_drops() {
        let (l, addr) = pair();
        let srv = thread::spawn(move || {
            let (s, _) = l.accept().unwrap();
            let mut seen = false;
            let r = answer(s, &pw(1), &mut |_| {
                seen = true;
                Some(vec![])
            });
            (matches!(r, Err(Fail::WrongCode)), seen)
        });
        let r = dial(TcpStream::connect(addr).unwrap(), &pw(2), b"secret payload");
        assert!(matches!(r, Err(Fail::WrongCode)), "{r:?}");
        // The listener saw a wrong code and never a payload.
        assert_eq!(srv.join().unwrap(), (true, false));
    }

    #[test]
    fn invite_and_pairing_passwords_differ_for_one_key() {
        let k = [7u8; 32];
        let (l, addr) = pair();
        let srv = thread::spawn(move || {
            let (s, _) = l.accept().unwrap();
            answer(
                s,
                &Password::from_key(super::super::CodeKind::Invite, &k),
                &mut |_| Some(vec![]),
            )
            .is_err()
        });
        let p = Password::from_key(super::super::CodeKind::Pairing, &k);
        assert!(matches!(
            dial(TcpStream::connect(addr).unwrap(), &p, b"x"),
            Err(Fail::WrongCode)
        ));
        assert!(srv.join().unwrap());
    }

    #[test]
    fn oversized_message_rejected_before_allocation() {
        let (l, addr) = pair();
        let srv = thread::spawn(move || {
            let (s, _) = l.accept().unwrap();
            answer(s, &pw(1), &mut |_| Some(vec![]))
        });
        let mut s = TcpStream::connect(addr).unwrap();
        // Claims 4 GiB: refused on the length alone (nothing that large is allocated or read).
        s.write_all(&u32::MAX.to_be_bytes()).unwrap();
        let r = srv.join().unwrap();
        assert!(
            matches!(&r, Err(Fail::Broken(m)) if m.contains("over")),
            "{r:?}"
        );
    }

    #[test]
    fn a_peer_that_stalls_is_timed_out() {
        let (l, addr) = pair();
        let srv = thread::spawn(move || {
            let (s, _) = l.accept().unwrap();
            let t = Instant::now();
            let r = answer(s, &pw(1), &mut |_| Some(vec![]));
            (r, t.elapsed())
        });
        // Connects, announces a 33-byte frame, then drips a byte now and then: never all of it.
        let mut s = TcpStream::connect(addr).unwrap();
        s.write_all(&[0, 0, 0, 33]).unwrap();
        for _ in 0..4 {
            thread::sleep(CONN_DEADLINE / 3);
            let _ = s.write_all(&[0]);
        }
        let (r, took) = srv.join().unwrap();
        assert!(matches!(r, Err(Fail::Timeout)), "{r:?}");
        assert!(took < CONN_DEADLINE * 2, "{took:?}");
    }
}
