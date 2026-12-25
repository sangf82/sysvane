//! The Levita Vision frame (docs/devices/lcd/protocol.md) and the one function that may send it.
//!
//! Safety: `Guarded` is an allowlist with two messages. `connect` sends the one handshake request (64 bytes,
//! command 0) and reads the reply; `send` re-reads the finished bytes and refuses anything that is not the
//! observed frame: magic, command 2, 1600x720, zero fill, format 2, a JPEG whose length matches the transfer.
//! Command types 4 and 5 (OTA) and every other command, size or format are refused by name. No flag unlocks a
//! refusal, and `transport` is private, so nothing else reaches the device.
//! Stop rule: no frame is sent until a handshake reply was read whose PM (byte 24) is 64, the only panel
//! captured. A zero byte, PM 32 or 50, any other PM, a short reply or a wrong magic all refuse every frame.

use std::time::Duration;

pub const WIDTH: u32 = 1600;
pub const HEIGHT: u32 = 720;
const HEADER: usize = 64;
const MAGIC: [u8; 4] = [0x12, 0x34, 0x56, 0x78];
const CMD_FRAME: u32 = 2;
const FORMAT_JPEG: u32 = 2;
const PM: usize = 24;
const SUB: usize = 36;
/// The only panel captured; any other PM is refused until a capture of it exists.
const PM_LEVITA: u8 = 64;
/// The only SUB captured with PM 64.
const SUB_LEVITA: u32 = 3;
const HANDSHAKE_TIMEOUT: Duration = Duration::from_millis(1000);
/// Observed frames are at most about 300 KB.
const MAX_JPEG: usize = 512 * 1024;

/// Seal token carrying the validated transfer slice, minted exclusively inside `frame::Guarded`.
/// Because `Transport::send` accepts only this token and no separate slice, a wrapping `Transport`
/// cannot swap or mutate the outbound bytes (Opus 4).
pub struct SendToken<'a> {
    bytes: &'a [u8],
}

impl<'a> SendToken<'a> {
    pub fn bytes(&self) -> &'a [u8] {
        self.bytes
    }
}

/// One bulk OUT transfer per frame, to endpoint 0x01.
pub trait Transport: Send + 'static {
    /// Opens the device and runs the USB host sequence. It sends nothing on the bulk endpoints.
    fn connect(&mut self) -> Result<(), String>;
    /// Sends one whole transfer; gives up after `timeout`. Accepts only `SendToken` from `Guarded`.
    fn send(&mut self, token: SendToken<'_>, timeout: Duration) -> Result<(), String>;
    /// Releases the device. Nothing is sent after this until `connect` succeeds again.
    fn disconnect(&mut self) {}
    /// Reads one transfer from IN 0x81 into `buf`; returns its length. Only the handshake uses it.
    fn read(&mut self, buf: &mut [u8], timeout: Duration) -> Result<usize, String>;
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().expect("four bytes"))
}

/// Header plus JPEG, or why the JPEG is not one the device takes.
pub fn build(jpeg: &[u8]) -> Result<Vec<u8>, String> {
    let mut f = vec![0u8; HEADER];
    f[..4].copy_from_slice(&MAGIC);
    f[4..8].copy_from_slice(&CMD_FRAME.to_le_bytes());
    f[8..12].copy_from_slice(&WIDTH.to_le_bytes());
    f[12..16].copy_from_slice(&HEIGHT.to_le_bytes());
    f[56..60].copy_from_slice(&FORMAT_JPEG.to_le_bytes());
    f[60..64].copy_from_slice(
        &u32::try_from(jpeg.len())
            .map_err(|_| "image too large")?
            .to_le_bytes(),
    );
    f.extend_from_slice(jpeg);
    check(&f)?;
    Ok(f)
}

/// The allowlist: Ok only for the observed frame.
pub fn check(f: &[u8]) -> Result<(), String> {
    if f.len() < HEADER + 4 {
        return Err("refused: shorter than a header and a JPEG".into());
    }
    if f[..4] != MAGIC {
        return Err("refused: wrong magic".into());
    }
    match u32_at(f, 4) {
        CMD_FRAME => {}
        4 | 5 => return Err("refused: OTA command type".into()),
        n => return Err(format!("refused: unknown command {n}")),
    }
    if (u32_at(f, 8), u32_at(f, 12)) != (WIDTH, HEIGHT) {
        return Err("refused: size is not 1600x720".into());
    }
    if f[16..56].iter().any(|b| *b != 0) {
        return Err("refused: header fill is not zero".into());
    }
    if u32_at(f, 56) != FORMAT_JPEG {
        return Err("refused: format is not JPEG".into());
    }
    let jpeg = &f[HEADER..];
    if jpeg.len() > MAX_JPEG {
        return Err("refused: JPEG larger than any frame observed".into());
    }
    if u32_at(f, 60) as usize != jpeg.len() {
        return Err("refused: length does not match the transfer".into());
    }
    if jpeg[..2] != [0xff, 0xd8] || jpeg[jpeg.len() - 2..] != [0xff, 0xd9] {
        return Err("refused: not a JPEG".into());
    }
    Ok(())
}

/// The handshake request, exactly: magic, command 0, zeros, u32 1 at offset 56.
fn handshake_request() -> [u8; HEADER] {
    let mut r = [0u8; HEADER];
    r[..4].copy_from_slice(&MAGIC);
    r[56] = 1;
    r
}

/// Reads the reply: Ok((PM, SUB)) only for a panel the allowlist knows.
pub fn check_reply(r: &[u8]) -> Result<(u8, u32), String> {
    if r.len() < HEADER {
        return Err("refused: handshake reply is short".into());
    }
    if r[..4] != MAGIC {
        return Err("refused: handshake reply has the wrong magic".into());
    }
    match r[PM] {
        0 => Err("refused: handshake reply not valid (PM byte is 0)".into()),
        32 | 50 => Err(format!("refused: PM {} panel (stop rule)", r[PM])),
        PM_LEVITA => match u32_at(r, SUB) {
            SUB_LEVITA => Ok((PM_LEVITA, SUB_LEVITA)),
            s => Err(format!(
                "refused: PM 64 with SUB {s} is not a captured panel"
            )),
        },
        n => Err(format!("refused: PM {n} is not a captured panel")),
    }
}

pub struct Guarded<T: Transport> {
    transport: T,
    /// (PM, SUB) of the last accepted handshake; None means no frame may be sent.
    panel: Option<(u8, u32)>,
}

impl<T: Transport> Guarded<T> {
    pub fn new(transport: T) -> Self {
        Self {
            transport,
            panel: None,
        }
    }

    pub fn disconnect(&mut self) {
        self.panel = None;
        self.transport.disconnect();
    }

    pub fn panel(&self) -> Option<(u8, u32)> {
        self.panel
    }

    /// Opens the device, sends the one handshake request and reads the reply. Nothing else is sent.
    pub fn connect(&mut self) -> Result<(), String> {
        self.panel = None;
        self.transport.connect()?;
        let req = handshake_request();
        self.transport
            .send(SendToken { bytes: &req }, HANDSHAKE_TIMEOUT)?;
        let mut buf = [0u8; 1024];
        let n = self.transport.read(&mut buf, HANDSHAKE_TIMEOUT)?;
        self.panel = Some(check_reply(&buf[..n])?);
        Ok(())
    }

    /// The only way for a frame to reach the device. A refused frame never reaches the transport.
    pub fn send(&mut self, frame: &[u8], timeout: Duration) -> Result<(), String> {
        if self.panel.is_none() {
            return Err("refused: no accepted handshake".into());
        }
        check(frame)?;
        self.transport.send(SendToken { bytes: frame }, timeout)
    }
}

#[cfg(test)]
pub mod fake {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use std::sync::{Arc, Mutex};

    /// A handshake reply as observed, with the given PM and SUB 3.
    pub fn reply(pm: u8) -> Vec<u8> {
        reply_sub(pm, 3)
    }

    pub fn reply_sub(pm: u8, sub: u8) -> Vec<u8> {
        let mut r = vec![0u8; 64];
        r[..4].copy_from_slice(&[0x12, 0x34, 0x56, 0x78]);
        r[4..12].copy_from_slice(b"SSCRM-V3");
        r[24] = pm;
        r[36] = sub;
        r
    }

    /// Records every frame; can be told to fail or hang.
    #[derive(Clone, Default)]
    pub struct FakeTransport {
        pub sent: Arc<Mutex<Vec<Vec<u8>>>>,
        pub connects: Arc<AtomicU32>,
        /// Handshake requests seen; they are not in `sent`.
        pub hello: Arc<AtomicU32>,
        /// What IN 0x81 returns; `None` is a valid PM 64 reply.
        pub reply: Arc<Mutex<Option<Vec<u8>>>>,
        pub fail: Arc<AtomicBool>,
        pub hang: Arc<AtomicBool>,
    }

    impl Transport for FakeTransport {
        fn connect(&mut self) -> Result<(), String> {
            self.connects.fetch_add(1, Ordering::SeqCst);
            if self.fail.load(Ordering::SeqCst) {
                return Err("no device".into());
            }
            Ok(())
        }
        fn send(&mut self, token: SendToken<'_>, _: Duration) -> Result<(), String> {
            let transfer = token.bytes();
            while self.hang.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(5));
            }
            if self.fail.load(Ordering::SeqCst) {
                return Err("unplugged".into());
            }
            if transfer.len() == 64 && transfer[4] == 0 {
                self.hello.fetch_add(1, Ordering::SeqCst);
            } else {
                self.sent.lock().unwrap().push(transfer.to_vec());
            }
            Ok(())
        }
        fn read(&mut self, buf: &mut [u8], _: Duration) -> Result<usize, String> {
            let r = self
                .reply
                .lock()
                .unwrap()
                .clone()
                .unwrap_or_else(|| reply(64));
            buf[..r.len()].copy_from_slice(&r);
            Ok(r.len())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fake::FakeTransport;
    use super::*;

    pub const JPEG: [u8; 6] = [0xff, 0xd8, 1, 2, 0xff, 0xd9];
    const T: Duration = Duration::from_secs(1);

    fn good() -> Vec<u8> {
        build(&JPEG).unwrap()
    }

    fn refused(mutate: impl FnOnce(&mut Vec<u8>), why: &str) {
        let t = FakeTransport::default();
        let mut g = Guarded::new(t.clone());
        g.connect().unwrap();
        let mut f = good();
        mutate(&mut f);
        let e = g.send(&f, T).unwrap_err();
        assert!(e.contains(why), "{e}");
        assert!(
            t.sent.lock().unwrap().is_empty(),
            "{why} reached the transport"
        );
    }

    #[test]
    fn a_valid_frame_is_sent_whole() {
        let t = FakeTransport::default();
        let mut g = Guarded::new(t.clone());
        g.connect().unwrap();
        let f = good();
        assert_eq!(&f[..8], [0x12, 0x34, 0x56, 0x78, 2, 0, 0, 0]);
        assert_eq!(f.len(), 64 + JPEG.len());
        g.send(&f, T).unwrap();
        assert_eq!(*t.sent.lock().unwrap(), vec![f]);
    }

    fn handshake_with(
        reply: Vec<u8>,
    ) -> (FakeTransport, Guarded<FakeTransport>, Result<(), String>) {
        let t = FakeTransport::default();
        *t.reply.lock().unwrap() = Some(reply);
        let mut g = Guarded::new(t.clone());
        let r = g.connect();
        (t, g, r)
    }

    #[test]
    fn a_valid_handshake_is_accepted_and_its_request_is_exact() {
        let (t, g, r) = handshake_with(fake::reply(64));
        r.unwrap();
        assert_eq!(g.panel(), Some((64, 3)));
        assert_eq!(t.hello.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert!(
            t.sent.lock().unwrap().is_empty(),
            "connect sends only the handshake"
        );
        let q = handshake_request();
        assert_eq!(q[..8], [0x12, 0x34, 0x56, 0x78, 0, 0, 0, 0]);
        assert_eq!(q[56..60], [1, 0, 0, 0]);
        assert!(q[8..56].iter().all(|b| *b == 0) && q[60..].iter().all(|b| *b == 0));
    }

    #[test]
    fn a_bad_reply_refuses_every_frame() {
        let mut magic = fake::reply(64);
        magic[0] = 0;
        let mut zero = fake::reply(64);
        zero[24] = 0;
        for (name, reply) in [
            ("magic", magic),
            ("zero PM byte", zero),
            ("PM 32", fake::reply(32)),
            ("PM 50", fake::reply(50)),
            ("PM 63", fake::reply(63)),
            ("SUB 0", fake::reply_sub(64, 0)),
            ("SUB 2", fake::reply_sub(64, 2)),
            ("SUB 4", fake::reply_sub(64, 4)),
            ("short", fake::reply(64)[..40].to_vec()),
            ("empty", Vec::new()),
        ] {
            let (t, mut g, r) = handshake_with(reply);
            assert!(r.unwrap_err().contains("refused"), "{name}");
            assert_eq!(g.panel(), None, "{name}");
            let e = g.send(&good(), T).unwrap_err();
            assert!(e.contains("no accepted handshake"), "{name}: {e}");
            assert!(t.sent.lock().unwrap().is_empty(), "{name} sent a frame");
        }
    }

    #[test]
    fn a_frame_before_a_handshake_and_a_handshake_as_a_frame_are_refused() {
        let t = FakeTransport::default();
        let mut g = Guarded::new(t.clone());
        assert!(g.send(&good(), T).is_err());
        g.connect().unwrap();
        assert!(g.send(&handshake_request(), T).is_err());
        assert!(t.sent.lock().unwrap().is_empty());
    }

    #[test]
    fn a_second_handshake_works_and_a_failed_one_closes_the_gate() {
        let (t, mut g, r) = handshake_with(fake::reply(64));
        r.unwrap();
        g.send(&good(), T).unwrap();
        *t.reply.lock().unwrap() = Some(fake::reply(32));
        assert!(g.connect().is_err());
        assert!(g.send(&good(), T).is_err());
        *t.reply.lock().unwrap() = None;
        g.connect().unwrap();
        g.send(&good(), T).unwrap();
        assert_eq!(t.sent.lock().unwrap().len(), 2);
    }

    #[test]
    fn everything_off_the_allowlist_is_refused_and_never_sent() {
        refused(|f| f[4] = 4, "OTA");
        refused(|f| f[4] = 5, "OTA");
        refused(|f| f[4] = 3, "unknown command 3");
        refused(|f| f[4] = 0, "unknown command 0");
        refused(|f| f[0] = 0, "magic");
        refused(|f| f[8] = 0x41, "size");
        refused(|f| f[12] = 0, "size");
        refused(|f| f[20] = 1, "fill");
        refused(|f| f[56] = 1, "format");
        refused(|f| f[64] = 0, "not a JPEG");
        refused(|f| *f.last_mut().unwrap() = 0, "not a JPEG");
        refused(|f| f[60] += 1, "length");
        refused(|f| f.push(0), "length");
        refused(|f| f.truncate(30), "shorter");
    }

    #[test]
    fn a_bad_jpeg_is_not_built() {
        assert!(build(&[1, 2, 3, 4, 5, 6]).is_err());
        assert!(build(&[]).is_err());
        let mut big = vec![0u8; MAX_JPEG + 1];
        big[..2].copy_from_slice(&[0xff, 0xd8]);
        big[MAX_JPEG - 1..].copy_from_slice(&[0xff, 0xd9]);
        assert!(build(&big).unwrap_err().contains("larger"));
    }
}
