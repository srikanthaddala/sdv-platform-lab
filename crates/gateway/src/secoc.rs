//! AUTOSAR SecOC for the CAN-FD links: CMAC-AES-128 over (data id || payload || full freshness), truncated to 24 bits,
//! with the freshness truncated to 8 bits on the wire. Replays and forgeries are rejected and counted.
use aes::Aes128;
use cmac::{Cmac, Mac};

pub const FRESHNESS_BYTES: usize = 1;
pub const MAC_BYTES: usize = 3;
pub const OVERHEAD: usize = FRESHNESS_BYTES + MAC_BYTES;

/// Sample key (the lab's "Key ID 0x07"). Real deployments provision this into an HSM.
pub const DEMO_KEY: [u8; 16] = *b"SDV-LAB-SECOC-07";

fn mac(key: &[u8; 16], data_id: u16, payload: &[u8], freshness: u64) -> [u8; MAC_BYTES] {
    let mut m = <Cmac<Aes128> as Mac>::new_from_slice(key).expect("16-byte key");
    m.update(&data_id.to_be_bytes());
    m.update(payload);
    m.update(&freshness.to_be_bytes());
    let full = m.finalize().into_bytes();
    [full[0], full[1], full[2]]
}

#[derive(Debug, Clone)]
pub struct Tx {
    pub data_id: u16,
    key: [u8; 16],
    counter: u64,
}

impl Tx {
    pub fn new(data_id: u16, key: [u8; 16]) -> Self {
        Self { data_id, key, counter: 0 }
    }
    /// payload || truncated freshness || 24-bit MAC
    pub fn protect(&mut self, payload: &[u8]) -> Vec<u8> {
        self.counter += 1;
        let mut out = payload.to_vec();
        out.push(self.counter as u8);
        out.extend_from_slice(&mac(&self.key, self.data_id, payload, self.counter));
        out
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecocError {
    TooShort,
    /// The frame authenticates but its freshness is not newer than the last accepted one: a replay.
    Replay,
    /// MAC mismatch: forged, corrupted, or from too long ago to reconstruct the freshness.
    BadMac,
}

#[derive(Debug, Clone)]
pub struct Rx {
    pub data_id: u16,
    key: [u8; 16],
    last: u64,
    pub verified: u64,
    pub rejected: u64,
}

impl Rx {
    pub fn new(data_id: u16, key: [u8; 16]) -> Self {
        Self { data_id, key, last: 0, verified: 0, rejected: 0 }
    }

    /// `frame` is `payload || freshness || mac` (without CAN-FD padding). Returns the payload when authentic and fresh.
    pub fn verify(&mut self, frame: &[u8]) -> Result<Vec<u8>, SecocError> {
        let r = self.check(frame);
        match r {
            Ok(_) => self.verified += 1,
            Err(_) => self.rejected += 1,
        }
        r
    }

    fn check(&mut self, frame: &[u8]) -> Result<Vec<u8>, SecocError> {
        if frame.len() < OVERHEAD {
            return Err(SecocError::TooShort);
        }
        let (payload, tail) = frame.split_at(frame.len() - OVERHEAD);
        let trunc = tail[0] as u64;
        let got = &tail[1..];
        // Reconstruct the full freshness from the truncated one and the last accepted value.
        let same_epoch = (self.last & !0xFF) | trunc;
        let candidate = if same_epoch > self.last { same_epoch } else { same_epoch + 0x100 };
        if mac(&self.key, self.data_id, payload, candidate) == got {
            self.last = candidate;
            return Ok(payload.to_vec());
        }
        if same_epoch <= self.last && mac(&self.key, self.data_id, payload, same_epoch) == got {
            return Err(SecocError::Replay);
        }
        Err(SecocError::BadMac)
    }
}
