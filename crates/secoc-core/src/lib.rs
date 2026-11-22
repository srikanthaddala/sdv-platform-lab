//! SecOC without allocation: the same code runs in the gateway and in firmware on a Cortex-M.
//! MAC = CMAC-AES-128(data id || payload || full freshness), truncated to 24 bits. The wire carries the freshness
//! truncated to 8 bits; the receiver reconstructs the full value from its last accepted one.
#![no_std]

use aes::Aes128;
use cmac::{Cmac, Mac};

pub const FRESHNESS_BYTES: usize = 1;
pub const MAC_BYTES: usize = 3;
pub const OVERHEAD: usize = FRESHNESS_BYTES + MAC_BYTES;

/// Sample key (the lab's "Key ID 0x07"). Real deployments provision this into an HSM.
pub const DEMO_KEY: [u8; 16] = *b"SDV-LAB-SECOC-07";

pub fn mac(key: &[u8; 16], data_id: u16, payload: &[u8], freshness: u64) -> [u8; MAC_BYTES] {
    let mut m = <Cmac<Aes128> as Mac>::new_from_slice(key).expect("16-byte key");
    m.update(&data_id.to_be_bytes());
    m.update(payload);
    m.update(&freshness.to_be_bytes());
    let full = m.finalize().into_bytes();
    [full[0], full[1], full[2]]
}

/// Sender state: a monotonically increasing freshness counter.
#[derive(Debug, Clone)]
pub struct Tx {
    pub data_id: u16,
    key: [u8; 16],
    counter: u64,
}

impl Tx {
    pub const fn new(data_id: u16, key: [u8; 16]) -> Self {
        Self { data_id, key, counter: 0 }
    }
    /// Write `payload || freshness || mac` into `out`; returns the length, or `None` if `out` is too small.
    pub fn protect_into(&mut self, payload: &[u8], out: &mut [u8]) -> Option<usize> {
        let n = payload.len() + OVERHEAD;
        if out.len() < n {
            return None;
        }
        self.counter += 1;
        out[..payload.len()].copy_from_slice(payload);
        out[payload.len()] = self.counter as u8;
        out[payload.len() + 1..n].copy_from_slice(&mac(&self.key, self.data_id, payload, self.counter));
        Some(n)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    TooShort,
    /// Authentic but not newer than the last accepted frame: a replay.
    Replay,
    /// MAC mismatch: forged, corrupted, or too old to reconstruct.
    BadMac,
}

/// Receiver state.
#[derive(Debug, Clone)]
pub struct Rx {
    pub data_id: u16,
    key: [u8; 16],
    last: u64,
}

impl Rx {
    pub const fn new(data_id: u16, key: [u8; 16]) -> Self {
        Self { data_id, key, last: 0 }
    }

    /// Verify `frame = payload || freshness || mac`. On success returns the payload slice and advances freshness.
    pub fn verify<'a>(&mut self, frame: &'a [u8]) -> Result<&'a [u8], Error> {
        if frame.len() < OVERHEAD {
            return Err(Error::TooShort);
        }
        let (payload, tail) = frame.split_at(frame.len() - OVERHEAD);
        let trunc = tail[0] as u64;
        let got = &tail[1..];
        let same_epoch = (self.last & !0xFF) | trunc;
        let candidate = if same_epoch > self.last { same_epoch } else { same_epoch + 0x100 };
        if mac(&self.key, self.data_id, payload, candidate) == got {
            self.last = candidate;
            return Ok(payload);
        }
        if same_epoch <= self.last && mac(&self.key, self.data_id, payload, same_epoch) == got {
            return Err(Error::Replay);
        }
        Err(Error::BadMac)
    }
}
