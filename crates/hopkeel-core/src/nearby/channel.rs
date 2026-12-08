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
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};
use hmac::{Hmac, Mac};
use sha2::Sha256;
use spake2::{Ed25519Group, Identity, Spake2};
use zeroize::Zeroizing;

use super::{Answer, Password};

type HmacSha256 = Hmac<Sha256>;

const DIALER: &[u8] = b"hopkeel nearby dialer v1";
const LISTENER: &[u8] = b"hopkeel nearby listener v1";
/// A SPAKE2 (Ed25519) message: a side byte and a point.
const SPAKE_LEN: usize = 33;
const CONFIRM_LEN: usize = 32;
/// The largest payload: a request ref's name and its bytes (`sync::MAX_REF_BYTES`), with room.
pub const MAX_PAYLOAD: usize = (64 << 10) + 1024;
/// The largest response: a pairing's approval with the personal vault's first copy (SS-R5),
/// the size a pairing file may have. Read only after both confirmations passed.
pub const MAX_RESPONSE: usize = crate::pairing_file::MAX_BYTES;
/// AEAD tag.
const TAG: usize = 16;

/// How long one connection may take, start to end, once both confirmations passed: room for
/// `MAX_RESPONSE` on a slow network.
#[cfg(not(test))]
pub(super) const CONN_DEADLINE: Duration = Duration::from_secs(90);
#[cfg(test)]
pub(super) const CONN_DEADLINE: Duration = Duration::from_millis(1500);
/// How long the key exchange and both confirmations may take: an unauthenticated peer holds the
/// one connection for no longer than this.
#[cfg(not(test))]
pub(super) const HANDSHAKE_DEADLINE: Duration = Duration::from_secs(5);
#[cfg(test)]
pub(super) const HANDSHAKE_DEADLINE: Duration = Duration::from_millis(700);
/// The longest one read blocks before looking at the stop flag again. A shutdown does not wake a
/// blocked read on every OS (Windows), so a cancel is seen by polling.
const TICK: Duration = Duration::from_millis(100);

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

struct Conn<'a> {
    s: TcpStream,
    deadline: Instant,
    stop: &'a AtomicBool,
}

impl<'a> Conn<'a> {
    fn new(s: TcpStream, stop: &'a AtomicBool) -> Conn<'a> {
        Conn {
            s,
            deadline: Instant::now() + HANDSHAKE_DEADLINE,
            stop,
        }
    }

    /// Both confirmations passed: the exchange gets the normal deadline.
    fn authenticated(&mut self) {
        self.deadline = Instant::now() + CONN_DEADLINE;
    }

    fn left(&self) -> Result<Duration, Fail> {
        let d = self.deadline.saturating_duration_since(Instant::now());
        if d.is_zero() {
            Err(Fail::Timeout)
        } else {
            Ok(d)
        }
    }

    fn stopped(&self) -> Result<(), Fail> {
        if self.stop.load(Ordering::SeqCst) {
            Err(Fail::Broken("cancelled".into()))
        } else {
            Ok(())
        }
    }

    /// Fills `buf`, each read bounded by what is left of the deadline (a byte-at-a-time drip
    /// cannot stretch it) and by `TICK`, so a stop is seen within one tick. `at` survives a
    /// timed-out read, so no byte is lost across the retry.
    fn fill(&mut self, buf: &mut [u8]) -> Result<(), Fail> {
        let mut at = 0;
        while at < buf.len() {
            self.stopped()?;
            self.s.set_read_timeout(Some(self.left()?.min(TICK)))?;
            match self.s.read(&mut buf[at..]) {
                Ok(0) => return Err(Fail::Broken("connection closed".into())),
                Ok(n) => at += n,
                Err(e)
                    if matches!(
                        e.kind(),
                        ErrorKind::Interrupted | ErrorKind::WouldBlock | ErrorKind::TimedOut
                    ) => {}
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

    /// One frame, in one `write_all` under the deadline (not ticked: a timed-out partial write
    /// would lose its place, and a frame fits in the socket buffers).
    fn write(&mut self, body: &[u8]) -> Result<(), Fail> {
        self.stopped()?;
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
    shared: Zeroizing<Vec<u8>>,
    to_listener: Zeroizing<[u8; 32]>,
    to_dialer: Zeroizing<[u8; 32]>,
}

const DIALER_CONFIRM: &[u8] = b"dialer confirm";
const LISTENER_CONFIRM: &[u8] = b"listener confirm";

fn mac(key: &[u8], label: &[u8], a: &[u8], b: &[u8]) -> Result<HmacSha256, Fail> {
    let mut m =
        <HmacSha256 as Mac>::new_from_slice(key).map_err(|e| Fail::Broken(e.to_string()))?;
    m.update(label);
    m.update(a);
    m.update(b);
    Ok(m)
}

fn prf(key: &[u8], label: &[u8], a: &[u8], b: &[u8]) -> Result<Zeroizing<[u8; 32]>, Fail> {
    Ok(Zeroizing::new(
        mac(key, label, a, b)?.finalize().into_bytes().into(),
    ))
}

fn keys(shared: Zeroizing<Vec<u8>>, msg_a: &[u8], msg_b: &[u8]) -> Result<Keys, Fail> {
    Ok(Keys {
        to_listener: prf(&shared, b"to listener", msg_a, msg_b)?,
        to_dialer: prf(&shared, b"to dialer", msg_a, msg_b)?,
        shared,
    })
}

impl Keys {
    fn confirm(&self, label: &[u8], a: &[u8], b: &[u8]) -> Result<Zeroizing<[u8; 32]>, Fail> {
        prf(&self.shared, label, a, b)
    }

    /// Constant-time (`Mac::verify_slice`).
    fn confirms(&self, label: &[u8], a: &[u8], b: &[u8], theirs: &[u8]) -> bool {
        mac(&self.shared, label, a, b).is_ok_and(|m| m.verify_slice(theirs).is_ok())
    }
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
/// `stop` ends it within a tick.
pub(super) fn dial(
    s: TcpStream,
    pw: &Password,
    payload: &[u8],
    stop: &AtomicBool,
) -> Result<Vec<u8>, Fail> {
    if payload.len() > MAX_PAYLOAD {
        return Err(Fail::Broken("payload too large".into()));
    }
    let mut c = Conn::new(s, stop);
    let (a, b) = ids();
    let (st, msg_a) = Spake2::<Ed25519Group>::start_a(&pw.spake(), &a, &b);
    c.write(&msg_a)?;
    let msg_b = c.read_exact_frame(SPAKE_LEN)?;
    let shared = Zeroizing::new(
        st.finish(&msg_b)
            .map_err(|_| Fail::Broken("bad key exchange message".into()))?,
    );
    let k = keys(shared, &msg_a, &msg_b)?;
    c.write(&*k.confirm(DIALER_CONFIRM, &msg_a, &msg_b)?)?;
    // From here a listener has seen our confirmation and could test one guess at the code
    // against it: anything but its own valid confirmation (a wrong one, a stall, a close, junk)
    // counts as a wrong code, so a stalling listener gets no free retries.
    let ok = c
        .read_exact_frame(CONFIRM_LEN)
        .is_ok_and(|t| k.confirms(LISTENER_CONFIRM, &msg_a, &msg_b, &t));
    if !ok {
        return Err(Fail::WrongCode);
    }
    c.authenticated();
    c.write(&seal(&k.to_listener, payload)?)?;
    let resp = c.read(MAX_RESPONSE + TAG)?;
    open(&k.to_dialer, &resp)
}

/// The listener's side of one connection: `handle` sees the payload only once both
/// confirmations passed; a `Done` or `More` response is sent back, `Refuse` sends nothing.
/// `Ok(true)`: it was `Done`. `stop` ends it within a tick.
pub(super) fn answer(
    s: TcpStream,
    pw: &Password,
    handle: &mut dyn FnMut(&[u8]) -> Answer,
    stop: &AtomicBool,
) -> Result<bool, Fail> {
    let mut c = Conn::new(s, stop);
    let (a, b) = ids();
    let msg_a = c.read_exact_frame(SPAKE_LEN)?;
    let (st, msg_b) = Spake2::<Ed25519Group>::start_b(&pw.spake(), &a, &b);
    c.write(&msg_b)?;
    let shared = Zeroizing::new(
        st.finish(&msg_a)
            .map_err(|_| Fail::Broken("bad key exchange message".into()))?,
    );
    let k = keys(shared, &msg_a, &msg_b)?;
    let theirs = c.read_exact_frame(CONFIRM_LEN)?;
    if !k.confirms(DIALER_CONFIRM, &msg_a, &msg_b, &theirs) {
        return Err(Fail::WrongCode);
    }
    c.write(&*k.confirm(LISTENER_CONFIRM, &msg_a, &msg_b)?)?;
    c.authenticated();
    let sealed = c.read(MAX_PAYLOAD + TAG)?;
    let payload = Zeroizing::new(open(&k.to_listener, &sealed)?);
    let (resp, done) = match handle(&payload) {
        Answer::Done(r) => (r, true),
        Answer::More(r) => (r, false),
        Answer::Refuse => return Ok(false),
    };
    if resp.len() > MAX_RESPONSE {
        return Err(Fail::Broken("response too large".into()));
    }
    c.write(&seal(&k.to_dialer, &resp)?)?;
    Ok(done)
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;
    use std::thread;

    use super::*;

    /// Never set: these tests are not about stopping.
    static GO: AtomicBool = AtomicBool::new(false);

    fn pw(b: u8) -> Password {
        Password::from_key(super::super::CodeKind::Pairing, &[b; 32]).unwrap()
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
            let ok = answer(
                s,
                &pw(1),
                &mut |p| {
                    got = p.to_vec();
                    Answer::Done(b"held".to_vec())
                },
                &GO,
            )
            .unwrap();
            (ok, got)
        });
        let r = dial(
            TcpStream::connect(addr).unwrap(),
            &pw(1),
            b"request bytes",
            &GO,
        )
        .unwrap();
        assert_eq!(r, b"held");
        assert_eq!(srv.join().unwrap(), (true, b"request bytes".to_vec()));
    }

    #[test]
    fn wrong_code_fails_key_confirmation_and_drops() {
        let (l, addr) = pair();
        let srv = thread::spawn(move || {
            let (s, _) = l.accept().unwrap();
            let mut seen = false;
            let r = answer(
                s,
                &pw(1),
                &mut |_| {
                    seen = true;
                    Answer::Done(vec![])
                },
                &GO,
            );
            (matches!(r, Err(Fail::WrongCode)), seen)
        });
        let r = dial(
            TcpStream::connect(addr).unwrap(),
            &pw(2),
            b"secret payload",
            &GO,
        );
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
                &Password::from_key(super::super::CodeKind::Invite, &k).unwrap(),
                &mut |_| Answer::Done(vec![]),
                &GO,
            )
            .is_err()
        });
        let p = Password::from_key(super::super::CodeKind::Pairing, &k).unwrap();
        assert!(matches!(
            dial(TcpStream::connect(addr).unwrap(), &p, b"x", &GO),
            Err(Fail::WrongCode)
        ));
        assert!(srv.join().unwrap());
    }

    #[test]
    fn oversized_message_rejected_before_allocation() {
        let (l, addr) = pair();
        let srv = thread::spawn(move || {
            let (s, _) = l.accept().unwrap();
            answer(s, &pw(1), &mut |_| Answer::Done(vec![]), &GO)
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
            let r = answer(s, &pw(1), &mut |_| Answer::Done(vec![]), &GO);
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

    /// A fake listener that answers the key exchange, reads the dialer's confirmation (enough to
    /// test one guess offline) and then stalls: that is a wrong code, never a retryable timeout.
    #[test]
    fn listener_that_stalls_after_our_confirmation_counts_as_wrong_code() {
        let (l, addr) = pair();
        let srv = thread::spawn(move || {
            let (s, _) = l.accept().unwrap();
            let mut c = Conn::new(s, &GO);
            let (a, b) = ids();
            let _msg_a = c.read_exact_frame(SPAKE_LEN).unwrap();
            let (_st, msg_b) = Spake2::<Ed25519Group>::start_b(&pw(9).spake(), &a, &b);
            c.write(&msg_b).unwrap();
            let _confirm = c.read_exact_frame(CONFIRM_LEN).unwrap();
            thread::sleep(HANDSHAKE_DEADLINE * 2);
        });
        let r = dial(TcpStream::connect(addr).unwrap(), &pw(1), b"x", &GO);
        assert!(matches!(r, Err(Fail::WrongCode)), "{r:?}");
        srv.join().unwrap();
    }

    /// A frame that arrives in pieces more than a tick apart is read whole: no byte is lost
    /// across a timed-out read.
    #[test]
    fn a_frame_split_across_ticks_is_read_whole() {
        let (l, addr) = pair();
        let srv = thread::spawn(move || {
            let (s, _) = l.accept().unwrap();
            let mut got = vec![];
            let ok = answer(
                s,
                &pw(1),
                &mut |p| {
                    got = p.to_vec();
                    Answer::Done(b"held".to_vec())
                },
                &GO,
            );
            (ok.unwrap(), got)
        });
        // A pipe that holds back the first frame's last bytes for over a tick.
        let mut s = TcpStream::connect(addr).unwrap();
        let (a, b) = ids();
        let (st, msg_a) = Spake2::<Ed25519Group>::start_a(&pw(1).spake(), &a, &b);
        let mut frame = u32::try_from(msg_a.len()).unwrap().to_be_bytes().to_vec();
        frame.extend_from_slice(&msg_a);
        s.write_all(&frame[..10]).unwrap();
        thread::sleep(TICK * 3);
        s.write_all(&frame[10..]).unwrap();
        let mut c = Conn::new(s, &GO);
        let msg_b = c.read_exact_frame(SPAKE_LEN).unwrap();
        let k = keys(Zeroizing::new(st.finish(&msg_b).unwrap()), &msg_a, &msg_b).unwrap();
        c.write(&*k.confirm(DIALER_CONFIRM, &msg_a, &msg_b).unwrap())
            .unwrap();
        let t = c.read_exact_frame(CONFIRM_LEN).unwrap();
        assert!(k.confirms(LISTENER_CONFIRM, &msg_a, &msg_b, &t));
        c.authenticated();
        c.write(&seal(&k.to_listener, b"split").unwrap()).unwrap();
        let resp = c.read(MAX_PAYLOAD + TAG).unwrap();
        assert_eq!(open(&k.to_dialer, &resp).unwrap(), b"held");
        assert_eq!(srv.join().unwrap(), (true, b"split".to_vec()));
    }

    /// A stop is seen within a tick or so, even with no shutdown to wake the read.
    #[test]
    fn stop_ends_a_blocked_read_without_a_shutdown() {
        let (l, addr) = pair();
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let st = stop.clone();
        let srv = thread::spawn(move || {
            let (s, _) = l.accept().unwrap();
            answer(s, &pw(1), &mut |_| Answer::Done(vec![]), &st)
        });
        let _s = TcpStream::connect(addr).unwrap();
        thread::sleep(TICK);
        let t = Instant::now();
        stop.store(true, Ordering::SeqCst);
        let r = srv.join().unwrap();
        assert!(
            matches!(&r, Err(Fail::Broken(m)) if m == "cancelled"),
            "{r:?}"
        );
        assert!(t.elapsed() < TICK * 3, "{:?}", t.elapsed());
    }

    /// Until both confirmations pass, a peer holds the connection only `HANDSHAKE_DEADLINE`.
    #[test]
    fn unauthenticated_peer_gets_the_short_deadline() {
        let (l, addr) = pair();
        let srv = thread::spawn(move || {
            let (s, _) = l.accept().unwrap();
            let t = Instant::now();
            let r = answer(s, &pw(1), &mut |_| Answer::Done(vec![]), &GO);
            (r, t.elapsed())
        });
        let _s = TcpStream::connect(addr).unwrap();
        let (r, took) = srv.join().unwrap();
        assert!(matches!(r, Err(Fail::Timeout)), "{r:?}");
        assert!(took < CONN_DEADLINE, "{took:?}");
    }
}
