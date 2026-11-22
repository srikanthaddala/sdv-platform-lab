//! CAN-FD payloads for the zonal links, generated from the spec's `can_messages`, and a bus abstraction.
use spec_model::{CanMessage, CanSignal};
use std::io;
use twin_core::Twin;

pub const FD_LENGTHS: [usize; 8] = [8, 12, 16, 20, 24, 32, 48, 64];

pub fn fd_len(n: usize) -> usize {
    FD_LENGTHS.into_iter().find(|&x| x >= n).unwrap_or(64)
}

pub fn payload_len(m: &CanMessage) -> usize {
    m.signals.iter().map(|s| s.start_byte + s.bytes).max().unwrap_or(0)
}

fn raw_range(s: &CanSignal) -> (i64, i64) {
    let bits = s.bytes * 8;
    if s.signed { (-(1i64 << (bits - 1)), (1i64 << (bits - 1)) - 1) } else { (0, (1i64 << bits) - 1) }
}

fn put(buf: &mut [u8], s: &CanSignal, raw: i64) {
    let mask = if s.bytes == 8 { u64::MAX } else { (1u64 << (s.bytes * 8)) - 1 };
    let u = (raw as u64) & mask;
    for i in 0..s.bytes {
        buf[s.start_byte + i] = (u >> (8 * (s.bytes - 1 - i))) as u8;
    }
}

fn get(buf: &[u8], s: &CanSignal) -> i64 {
    let mut u = 0u64;
    for i in 0..s.bytes {
        u = (u << 8) | buf[s.start_byte + i] as u64;
    }
    if s.signed && s.bytes < 8 && u & (1 << (s.bytes * 8 - 1)) != 0 {
        u as i64 - (1i64 << (s.bytes * 8))
    } else {
        u as i64
    }
}

/// The message payload (exactly `payload_len` bytes, big-endian signals) for the current twin state.
pub fn encode(m: &CanMessage, tw: &Twin) -> Vec<u8> {
    let mut buf = vec![0u8; payload_len(m)];
    for s in &m.signals {
        let invalid = s.invalid_when.as_deref().is_some_and(|f| match f {
            "wss" => tw.f.wss,
            "cell_hot" => tw.f.cell_hot,
            "inv_oc" => tw.f.inv_oc,
            "link_r" => tw.f.link_r,
            _ => false,
        });
        let (lo, hi) = raw_range(s);
        let raw = if invalid {
            hi
        } else {
            let v = tw.numeric(&s.source).unwrap_or(0.0);
            (((v - s.offset) / s.factor).round() as i64).clamp(lo, hi)
        };
        put(&mut buf, s, raw);
    }
    buf
}

/// Physical values of every signal in a payload. `None` where the raw value is the all-ones "invalid" marker of a
/// signal that can be invalid.
pub fn decode(m: &CanMessage, payload: &[u8]) -> Vec<(String, Option<f64>)> {
    m.signals
        .iter()
        .map(|s| {
            let raw = get(payload, s);
            let (_, hi) = raw_range(s);
            let v = if s.invalid_when.is_some() && raw == hi { None } else { Some(raw as f64 * s.factor + s.offset) };
            (s.name.clone(), v)
        })
        .collect()
}

/// Pad to a valid CAN-FD length.
pub fn pad(mut data: Vec<u8>) -> Vec<u8> {
    data.resize(fd_len(data.len()), 0);
    data
}

/// Where frames go. SocketCAN on a real or virtual interface, or a mock in tests.
pub trait Bus: Send {
    fn send(&mut self, id: u32, data: &[u8]) -> io::Result<()>;
}

pub struct SocketCanBus(socketcan::CanFdSocket);

impl SocketCanBus {
    pub fn open(iface: &str) -> io::Result<Self> {
        use socketcan::Socket;
        Ok(Self(socketcan::CanFdSocket::open(iface)?))
    }
}

impl Bus for SocketCanBus {
    fn send(&mut self, id: u32, data: &[u8]) -> io::Result<()> {
        use socketcan::{CanFdFrame, EmbeddedFrame, Socket, StandardId};
        let sid = StandardId::new(id as u16).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "bad CAN id"))?;
        let f = CanFdFrame::new(sid, data).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "bad CAN-FD payload"))?;
        self.0.write_frame(&f)
    }
}

/// Where received frames come from. Returns `Ok(None)` when nothing arrived within the read timeout.
pub trait BusRx: Send {
    fn recv(&mut self) -> io::Result<Option<(u32, Vec<u8>)>>;
}

pub struct SocketCanRx(socketcan::CanFdSocket);

impl SocketCanRx {
    pub fn open(iface: &str) -> io::Result<Self> {
        use socketcan::Socket;
        let s = socketcan::CanFdSocket::open(iface)?;
        s.set_read_timeout(std::time::Duration::from_millis(5))?;
        Ok(Self(s))
    }
}

impl BusRx for SocketCanRx {
    fn recv(&mut self) -> io::Result<Option<(u32, Vec<u8>)>> {
        use socketcan::{CanAnyFrame, EmbeddedFrame, Frame, Socket};
        match self.0.read_frame() {
            Ok(CanAnyFrame::Normal(f)) => Ok(Some((f.raw_id(), f.data().to_vec()))),
            Ok(CanAnyFrame::Fd(f)) => Ok(Some((f.raw_id(), f.data().to_vec()))),
            Ok(_) => Ok(None),
            Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => Ok(None),
            Err(e) => Err(e),
        }
    }
}
