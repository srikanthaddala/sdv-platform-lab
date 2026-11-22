//! AUTOSAR SecOC for the CAN-FD links. The cryptography lives in `secoc-core` (no_std, shared with the ECU
//! firmware); this wrapper adds allocation and the verified/rejected counters the gateway reports.
pub use secoc_core::{Error as SecocError, DEMO_KEY, FRESHNESS_BYTES, MAC_BYTES, OVERHEAD};

#[derive(Debug, Clone)]
pub struct Tx {
    inner: secoc_core::Tx,
}

impl Tx {
    pub fn new(data_id: u16, key: [u8; 16]) -> Self {
        Self { inner: secoc_core::Tx::new(data_id, key) }
    }
    /// payload || truncated freshness || 24-bit MAC
    pub fn protect(&mut self, payload: &[u8]) -> Vec<u8> {
        let mut out = vec![0u8; payload.len() + OVERHEAD];
        self.inner.protect_into(payload, &mut out).expect("buffer sized for the overhead");
        out
    }
}

#[derive(Debug, Clone)]
pub struct Rx {
    inner: secoc_core::Rx,
    pub verified: u64,
    pub rejected: u64,
}

impl Rx {
    pub fn new(data_id: u16, key: [u8; 16]) -> Self {
        Self { inner: secoc_core::Rx::new(data_id, key), verified: 0, rejected: 0 }
    }
    pub fn verify(&mut self, frame: &[u8]) -> Result<Vec<u8>, SecocError> {
        match self.inner.verify(frame) {
            Ok(p) => {
                self.verified += 1;
                Ok(p.to_vec())
            }
            Err(e) => {
                self.rejected += 1;
                Err(e)
            }
        }
    }
}
