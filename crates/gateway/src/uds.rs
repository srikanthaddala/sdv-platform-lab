//! ISO 14229 UDS server for every ECU on the platform, bound to the twin. Ported from the Phase 1 lab; the security
//! lockout uses virtual time so a run is reproducible.
use spec_model::Spec;
use std::collections::HashMap;
use twin_core::rng::Rng;
use twin_core::spec::{component, UDS_DEMO_KEY_XOR, VIN};
use twin_core::Severity;
use twin_sim::{Command, Sim};

pub const NRC_SERVICE_NOT_SUPPORTED: u8 = 0x11;
pub const NRC_SUBFUNCTION_NOT_SUPPORTED: u8 = 0x12;
pub const NRC_INCORRECT_LENGTH: u8 = 0x13;
pub const NRC_SEQUENCE_ERROR: u8 = 0x24;
pub const NRC_OUT_OF_RANGE: u8 = 0x31;
pub const NRC_SECURITY_DENIED: u8 = 0x33;
pub const NRC_INVALID_KEY: u8 = 0x35;
pub const NRC_ATTEMPTS_EXCEEDED: u8 = 0x36;
pub const NRC_DELAY_NOT_EXPIRED: u8 = 0x37;
pub const NRC_SUBFUNCTION_NOT_IN_SESSION: u8 = 0x7E;
pub const NRC_SERVICE_NOT_IN_SESSION: u8 = 0x7F;

/// ECUs behind the rear zone link: unreachable while that link is down.
const REAR: [&str; 4] = ["zcr", "mcur", "bms", "obc"];
const LOCKOUT_MS: f64 = 10_000.0;

pub fn nrc_name(n: u8) -> &'static str {
    match n {
        0x11 => "serviceNotSupported",
        0x12 => "subFunctionNotSupported",
        0x13 => "incorrectMessageLength",
        0x24 => "requestSequenceError",
        0x31 => "requestOutOfRange",
        0x33 => "securityAccessDenied",
        0x35 => "invalidKey",
        0x36 => "exceededNumberOfAttempts",
        0x37 => "requiredTimeDelayNotExpired",
        0x7E => "subFunctionNotSupportedInActiveSession",
        0x7F => "serviceNotSupportedInActiveSession",
        _ => "",
    }
}

#[derive(Debug, Default, Clone)]
struct Ecu {
    session: u8,
    unlocked: bool,
    seed: u32,
    tries: u32,
    lock_until_ms: f64,
    challenge: bool,
}

pub struct UdsServer {
    spec: std::sync::Arc<Spec>,
    ecus: HashMap<String, Ecu>,
    rng: Rng,
}

fn neg(sid: u8, nrc: u8) -> Option<Vec<u8>> {
    Some(vec![0x7F, sid, nrc])
}

fn dtc_bytes(code: &str) -> [u8; 3] {
    let l = match code.as_bytes()[0] {
        b'P' => 0,
        b'C' => 1,
        b'B' => 2,
        _ => 3,
    };
    let n = u16::from_str_radix(&code[1..], 16).unwrap_or(0);
    [(l << 6) | ((n >> 8) as u8 & 0x3F), (n & 0xFF) as u8, 0]
}

impl UdsServer {
    pub fn new(spec: std::sync::Arc<Spec>, seed: u64) -> Self {
        Self { spec, ecus: HashMap::new(), rng: Rng::new(seed ^ 0x5eed_5eed) }
    }

    pub fn session(&self, ecu: &str) -> u8 {
        self.ecus.get(ecu).map(|e| e.session).filter(|s| *s != 0).unwrap_or(1)
    }
    pub fn unlocked(&self, ecu: &str) -> bool {
        self.ecus.get(ecu).is_some_and(|e| e.unlocked)
    }

    fn read_did(&self, sim: &Sim, ecu: &str, did: u16) -> Option<Vec<u8>> {
        let c = component(ecu)?;
        let text = |s: String| Some(s.into_bytes());
        match did {
            0xF190 => return text(VIN.to_string()),
            0xF18C => return text(format!("SN-{:04X}-26-0042", c.la)),
            0xF195 => return text("SW 3.2.1".to_string()),
            0xF187 => return text(format!("SDV-{}-A01", c.sn.replace(' ', "").to_uppercase())),
            _ => {}
        }
        let d = self.spec.dids.iter().find(|d| d.ecu == ecu && d.did == did as u32)?;
        let x = sim.twin.numeric(&d.source)?;
        let raw = ((x + d.offset) * d.scale).round().clamp(0.0, 65535.0) as u16;
        Some(raw.to_be_bytes().to_vec())
    }

    /// Handle one UDS request addressed to `ecu`. `None` means no response (timeout): unknown ECU or unreachable.
    pub fn request(&mut self, sim: &mut Sim, ecu: &str, q: &[u8]) -> Option<Vec<u8>> {
        component(ecu)?;
        if sim.twin.f.link_r && REAR.contains(&ecu) {
            return None;
        }
        let sid = *q.first()?;
        let now_ms = sim.time() * 1000.0;
        let st = self.ecus.entry(ecu.to_string()).or_default();
        if st.session == 0 {
            st.session = 1;
        }
        match sid {
            0x10 => {
                if q.len() != 2 {
                    return neg(sid, NRC_INCORRECT_LENGTH);
                }
                let s = q[1] & 0x7F;
                if ![1, 2, 3].contains(&s) {
                    return neg(sid, NRC_SUBFUNCTION_NOT_SUPPORTED);
                }
                if s == 2 && st.session != 3 {
                    return neg(sid, NRC_SUBFUNCTION_NOT_IN_SESSION);
                }
                st.session = s;
                if s == 1 {
                    st.unlocked = false;
                }
                Some(vec![0x50, s, 0, 0x32, 1, 0xF4])
            }
            0x3E => Some(vec![0x7E, 0]),
            0x11 => {
                st.session = 1;
                st.unlocked = false;
                Some(vec![0x51, q.get(1).copied().filter(|x| *x != 0).unwrap_or(1)])
            }
            0x22 => {
                if q.len() < 3 || (q.len() - 1) % 2 != 0 {
                    return neg(sid, NRC_INCORRECT_LENGTH);
                }
                let mut out = vec![0x62];
                for did in q[1..].chunks(2) {
                    let id = u16::from_be_bytes([did[0], did[1]]);
                    match self.read_did(sim, ecu, id) {
                        Some(b) => {
                            out.extend_from_slice(&did[..2]);
                            out.extend(b);
                        }
                        None => return neg(sid, NRC_OUT_OF_RANGE),
                    }
                }
                Some(out)
            }
            0x2E => {
                if q.len() < 4 {
                    return neg(sid, NRC_INCORRECT_LENGTH);
                }
                if st.session == 1 {
                    return neg(sid, NRC_SERVICE_NOT_IN_SESSION);
                }
                if !st.unlocked {
                    return neg(sid, NRC_SECURITY_DENIED);
                }
                if u16::from_be_bytes([q[1], q[2]]) != 0xF198 {
                    return neg(sid, NRC_OUT_OF_RANGE);
                }
                Some(vec![0x6E, q[1], q[2]])
            }
            0x27 => {
                if st.session == 1 {
                    return neg(sid, NRC_SERVICE_NOT_IN_SESSION);
                }
                if now_ms < st.lock_until_ms {
                    return neg(sid, NRC_DELAY_NOT_EXPIRED);
                }
                match q.get(1) {
                    Some(1) => {
                        if st.unlocked {
                            return Some(vec![0x67, 1, 0, 0, 0, 0]);
                        }
                        st.seed = (self.rng.next_u64() as u32).max(1);
                        let mut r = vec![0x67, 1];
                        r.extend_from_slice(&st.seed.to_be_bytes());
                        Some(r)
                    }
                    Some(2) => {
                        if st.seed == 0 {
                            return neg(sid, NRC_SEQUENCE_ERROR);
                        }
                        if q.len() != 6 {
                            return neg(sid, NRC_INCORRECT_LENGTH);
                        }
                        let key = u32::from_be_bytes([q[2], q[3], q[4], q[5]]);
                        if key == st.seed ^ UDS_DEMO_KEY_XOR {
                            st.unlocked = true;
                            st.tries = 0;
                            st.seed = 0;
                            return Some(vec![0x67, 2]);
                        }
                        st.tries += 1;
                        if st.tries >= 3 {
                            st.lock_until_ms = now_ms + LOCKOUT_MS;
                            st.tries = 0;
                            st.seed = 0;
                            let c = component(ecu).unwrap();
                            sim.twin.event(Severity::High, format!(
                                "Repeated invalid SecurityAccess keys on {} (0x{:04X}), 10 s lockout", c.sn, c.la));
                            return neg(sid, NRC_ATTEMPTS_EXCEEDED);
                        }
                        neg(sid, NRC_INVALID_KEY)
                    }
                    _ => neg(sid, NRC_SUBFUNCTION_NOT_SUPPORTED),
                }
            }
            0x29 => {
                if st.session == 1 {
                    return neg(sid, NRC_SERVICE_NOT_IN_SESSION);
                }
                match q.get(1) {
                    Some(1) => {
                        st.challenge = true;
                        let mut r = vec![0x69, 1, 0x11, 0, 16];
                        r.extend((0..16).map(|_| self.rng.next_u64() as u8));
                        Some(r)
                    }
                    Some(3) => {
                        if !st.challenge {
                            return neg(sid, NRC_SEQUENCE_ERROR);
                        }
                        st.unlocked = true;
                        st.challenge = false;
                        Some(vec![0x69, 3, 0x12])
                    }
                    _ => neg(sid, NRC_SUBFUNCTION_NOT_SUPPORTED),
                }
            }
            0x19 => match q.get(1) {
                Some(2) => {
                    let mask = q.get(2).copied().unwrap_or(0xFF);
                    let mut r = vec![0x59, 2, 0xFF];
                    for d in sim.twin.dtcs.iter().filter(|d| d.ecu == ecu && d.status & mask != 0) {
                        r.extend_from_slice(&dtc_bytes(&d.code));
                        r.push(d.status);
                    }
                    Some(r)
                }
                Some(1) => {
                    let n = sim.twin.dtcs.iter().filter(|d| d.ecu == ecu).count() as u8;
                    Some(vec![0x59, 1, 0xFF, 1, 0, n])
                }
                _ => neg(sid, NRC_SUBFUNCTION_NOT_SUPPORTED),
            },
            0x14 => {
                let _ = sim.command(Command::ClearDtcs { ecu: ecu.to_string() });
                Some(vec![0x54])
            }
            0x31 => {
                if q.len() < 4 {
                    return neg(sid, NRC_INCORRECT_LENGTH);
                }
                if q[1] != 1 && q[1] != 3 {
                    return neg(sid, NRC_SUBFUNCTION_NOT_SUPPORTED);
                }
                let rid = u16::from_be_bytes([q[2], q[3]]);
                if ecu == "bms" && rid == 0x0203 {
                    if st.session == 1 {
                        return neg(sid, NRC_SERVICE_NOT_IN_SESSION);
                    }
                    return Some(vec![0x71, q[1], q[2], q[3], if q[1] == 1 { 0 } else { 2 }]);
                }
                if rid == 0xFF00 {
                    if st.session != 2 {
                        return neg(sid, NRC_SERVICE_NOT_IN_SESSION);
                    }
                    if !st.unlocked {
                        return neg(sid, NRC_SECURITY_DENIED);
                    }
                    return Some(vec![0x71, 1, 0xFF, 0, 0]);
                }
                neg(sid, NRC_OUT_OF_RANGE)
            }
            0x85 => {
                if st.session == 1 {
                    return neg(sid, NRC_SERVICE_NOT_IN_SESSION);
                }
                Some(vec![0xC5, q.get(1).copied().unwrap_or(0)])
            }
            _ => neg(sid, NRC_SERVICE_NOT_SUPPORTED),
        }
    }
}

/// Human-readable meaning of a response, for logs and the web console.
pub fn explain(sim: &Sim, server: &UdsServer, ecu: &str, q: &[u8], r: Option<&[u8]>) -> String {
    let Some(r) = r else { return "No response (P2 timeout, ECU unreachable)".into() };
    if r[0] == 0x7F {
        return format!("Negative: NRC 0x{:02X} {}", r[2], nrc_name(r[2]));
    }
    match r[0] {
        0x50 => format!("Session {}, P2 50 ms, P2* 5 s", match r[1] { 1 => "default", 2 => "programming", _ => "extended" }),
        0x62 => match server.read_did(sim, ecu, u16::from_be_bytes([q[1], q[2]])) {
            Some(b) => String::from_utf8(b.clone()).unwrap_or_else(|_| format!("{:02X?}", b)),
            None => String::new(),
        },
        0x67 => if r[1] == 1 { "Seed issued".into() } else { "Security access granted".into() },
        0x69 => if r[1] == 1 { "Certificate verified, challenge issued".into() } else { "Proof of ownership verified, authenticated".into() },
        0x59 => format!("{} DTC record bytes", r.len() - 3),
        0x54 => "DTCs cleared (active faults will re-set)".into(),
        0x71 => "Routine accepted".into(),
        0x51 => "ECU reset, back to default session".into(),
        0x6E => "Write accepted".into(),
        0x7E => "Tester present OK".into(),
        0xC5 => "DTC setting control OK".into(),
        _ => String::new(),
    }
}

/// Text of a DID, for tests and clients.
pub fn did_text(sim: &Sim, server: &UdsServer, ecu: &str, did: u16) -> Option<String> {
    server.read_did(sim, ecu, did).and_then(|b| String::from_utf8(b).ok())
}
