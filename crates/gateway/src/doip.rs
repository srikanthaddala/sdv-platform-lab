//! ISO 13400-2 DoIP (version 0x02): framing and the entity-side message handling. TCP and UDP transports live in hub.rs.
use twin_core::spec::{DOIP_GATEWAY, VIN};

pub const PROTOCOL_VERSION: u8 = 0x02;
pub const HEADER_LEN: usize = 8;
pub const MAX_PAYLOAD: u32 = 0x4000;

pub mod ptype {
    pub const HEADER_NACK: u16 = 0x0000;
    pub const VEHICLE_ID_REQ: u16 = 0x0001;
    pub const VEHICLE_ID_REQ_VIN: u16 = 0x0003;
    pub const VEHICLE_ANNOUNCE: u16 = 0x0004;
    pub const ROUTING_REQ: u16 = 0x0005;
    pub const ROUTING_RES: u16 = 0x0006;
    pub const ALIVE_REQ: u16 = 0x0007;
    pub const ALIVE_RES: u16 = 0x0008;
    pub const POWER_REQ: u16 = 0x4001;
    pub const POWER_RES: u16 = 0x4002;
    pub const STATUS_REQ: u16 = 0x4003;
    pub const STATUS_RES: u16 = 0x4004;
    pub const DIAG: u16 = 0x8001;
    pub const DIAG_ACK: u16 = 0x8002;
    pub const DIAG_NACK: u16 = 0x8003;
}

pub fn encode(payload_type: u16, payload: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(HEADER_LEN + payload.len());
    v.extend_from_slice(&[PROTOCOL_VERSION, !PROTOCOL_VERSION]);
    v.extend_from_slice(&payload_type.to_be_bytes());
    v.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    v.extend_from_slice(payload);
    v
}

#[derive(Debug, PartialEq, Eq)]
pub enum Parsed<'a> {
    Incomplete,
    Frame { ptype: u16, payload: &'a [u8], consumed: usize },
    /// Generic header NACK code (0x00 incorrect pattern, 0x02 too large).
    Invalid(u8),
}

pub fn parse(buf: &[u8]) -> Parsed<'_> {
    if buf.len() < HEADER_LEN {
        return Parsed::Incomplete;
    }
    if buf[0] != PROTOCOL_VERSION || buf[1] != !PROTOCOL_VERSION {
        return Parsed::Invalid(0x00);
    }
    let ptype = u16::from_be_bytes([buf[2], buf[3]]);
    let len = u32::from_be_bytes([buf[4], buf[5], buf[6], buf[7]]);
    if len > MAX_PAYLOAD {
        return Parsed::Invalid(0x02);
    }
    let total = HEADER_LEN + len as usize;
    if buf.len() < total {
        return Parsed::Incomplete;
    }
    Parsed::Frame { ptype, payload: &buf[HEADER_LEN..total], consumed: total }
}

pub enum DiagResult {
    UnknownTarget,
    NoResponse,
    Response(Vec<u8>),
}

/// Where diagnostic messages go (the twin's UDS server).
pub trait DiagTarget {
    fn diag(&mut self, source: u16, target: u16, uds: &[u8]) -> DiagResult;
}

/// Static identity of this DoIP entity.
#[derive(Debug, Clone)]
pub struct Entity {
    pub vin: [u8; 17],
    pub logical_address: u16,
    pub eid: [u8; 6],
    pub gid: [u8; 6],
}

impl Default for Entity {
    fn default() -> Self {
        let mut vin = [b'0'; 17];
        for (d, s) in vin.iter_mut().zip(VIN.bytes()) {
            *d = s;
        }
        Self { vin, logical_address: DOIP_GATEWAY as u16, eid: [0x02, 0x5D, 0x63, 0x00, 0x00, 0x01], gid: [0x02, 0x5D, 0x63, 0x00, 0x00, 0x01] }
    }
}

impl Entity {
    pub fn announcement(&self) -> Vec<u8> {
        let mut p = Vec::with_capacity(33);
        p.extend_from_slice(&self.vin);
        p.extend_from_slice(&self.logical_address.to_be_bytes());
        p.extend_from_slice(&self.eid);
        p.extend_from_slice(&self.gid);
        p.push(0x00); // no further action required
        p.push(0x00); // VIN/GID synchronised
        encode(ptype::VEHICLE_ANNOUNCE, &p)
    }

    /// UDP side: vehicle identification only. Returns the reply frame, if any.
    pub fn handle_udp(&self, ptype: u16, payload: &[u8]) -> Option<Vec<u8>> {
        match ptype {
            ptype::VEHICLE_ID_REQ if payload.is_empty() => Some(self.announcement()),
            ptype::VEHICLE_ID_REQ_VIN if payload == self.vin => Some(self.announcement()),
            ptype::VEHICLE_ID_REQ | ptype::VEHICLE_ID_REQ_VIN => Some(encode(ptype::HEADER_NACK, &[0x04])),
            _ => None,
        }
    }
}

/// One TCP connection.
#[derive(Debug, Default)]
pub struct Session {
    pub tester: Option<u16>,
}

fn valid_tester(sa: u16) -> bool {
    (0x0E00..=0x0EFF).contains(&sa)
}

impl Session {
    /// Handle one decoded frame, returning the frames to send back, in order.
    pub fn handle(&mut self, entity: &Entity, ptype: u16, payload: &[u8], target: &mut dyn DiagTarget) -> Vec<Vec<u8>> {
        match ptype {
            ptype::VEHICLE_ID_REQ | ptype::VEHICLE_ID_REQ_VIN => entity.handle_udp(ptype, payload).into_iter().collect(),
            ptype::ROUTING_REQ => {
                if payload.len() != 7 && payload.len() != 11 {
                    return vec![encode(ptype::HEADER_NACK, &[0x04])];
                }
                let sa = u16::from_be_bytes([payload[0], payload[1]]);
                let atype = payload[2];
                let code = if !valid_tester(sa) {
                    0x00
                } else if let Some(prev) = self.tester.filter(|p| *p != sa) {
                    let _ = prev;
                    0x02
                } else if atype != 0x00 && atype != 0x01 {
                    0x06
                } else {
                    0x10
                };
                if code == 0x10 {
                    self.tester = Some(sa);
                }
                let mut p = Vec::new();
                p.extend_from_slice(&sa.to_be_bytes());
                p.extend_from_slice(&entity.logical_address.to_be_bytes());
                p.push(code);
                p.extend_from_slice(&[0, 0, 0, 0]);
                vec![encode(ptype::ROUTING_RES, &p)]
            }
            ptype::ALIVE_REQ => match self.tester {
                Some(sa) => vec![encode(ptype::ALIVE_RES, &sa.to_be_bytes())],
                None => vec![],
            },
            ptype::ALIVE_RES => vec![],
            ptype::POWER_REQ => vec![encode(ptype::POWER_RES, &[0x01])],
            ptype::STATUS_REQ => {
                let mut p = vec![0x00, 0x01, self.tester.is_some() as u8];
                p.extend_from_slice(&MAX_PAYLOAD.to_be_bytes());
                vec![encode(ptype::STATUS_RES, &p)]
            }
            ptype::DIAG => {
                if payload.len() < 5 {
                    return vec![encode(ptype::HEADER_NACK, &[0x04])];
                }
                let sa = u16::from_be_bytes([payload[0], payload[1]]);
                let ta = u16::from_be_bytes([payload[2], payload[3]]);
                let nack = |code: u8| {
                    let mut p = Vec::new();
                    p.extend_from_slice(&ta.to_be_bytes());
                    p.extend_from_slice(&sa.to_be_bytes());
                    p.push(code);
                    p.extend_from_slice(&payload[4..payload.len().min(8)]);
                    vec![encode(ptype::DIAG_NACK, &p)]
                };
                if self.tester != Some(sa) {
                    return nack(0x02);
                }
                match target.diag(sa, ta, &payload[4..]) {
                    DiagResult::UnknownTarget => nack(0x03),
                    DiagResult::NoResponse => vec![ack(sa, ta, payload)],
                    DiagResult::Response(r) => {
                        let mut p = Vec::with_capacity(4 + r.len());
                        p.extend_from_slice(&ta.to_be_bytes());
                        p.extend_from_slice(&sa.to_be_bytes());
                        p.extend_from_slice(&r);
                        vec![ack(sa, ta, payload), encode(ptype::DIAG, &p)]
                    }
                }
            }
            _ => vec![encode(ptype::HEADER_NACK, &[0x01])],
        }
    }
}

fn ack(sa: u16, ta: u16, req: &[u8]) -> Vec<u8> {
    let mut p = Vec::new();
    p.extend_from_slice(&ta.to_be_bytes());
    p.extend_from_slice(&sa.to_be_bytes());
    p.push(0x00);
    p.extend_from_slice(&req[4..req.len().min(8)]);
    encode(ptype::DIAG_ACK, &p)
}
