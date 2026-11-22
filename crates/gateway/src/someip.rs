//! AUTOSAR SOME/IP over UDP and SOME/IP-SD, for the services in the spec. Pure state machine; the UDP transport is
//! `net::serve_someip`.
//!
//! What the lab gets from it: real service discovery and subscribable events carrying the twin's values, and a real
//! attack surface. `TractionTorque.Set` stands in for the VCU-to-inverter command: while the link protection is on it
//! needs a valid SecOC tag, without one a forged request is dropped; with protection off (or with a stolen key) a request
//! from the network reaches the rear motor. Discovery traffic is rate limited per source, so a flood is throttled, or,
//! if the limit is set above the HPC's capacity, saturates it.
use crate::can;
use crate::secoc;
use spec_model::{SomeIp, SomeIpService};
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use twin_core::{Key, Severity, Twin};
use twin_sim::Command;

pub const HEADER_LEN: usize = 16;
pub const SD_SERVICE: u16 = 0xFFFF;
pub const SD_METHOD: u16 = 0x8100;
/// Discovery messages per second the HPC can process before it saturates.
pub const HPC_SD_CAPACITY: u32 = 1000;
const TTL_S: u32 = 3;

pub mod mtype {
    pub const REQUEST: u8 = 0x00;
    pub const REQUEST_NO_RETURN: u8 = 0x01;
    pub const NOTIFICATION: u8 = 0x02;
    pub const RESPONSE: u8 = 0x80;
    pub const ERROR: u8 = 0x81;
}

pub mod rc {
    pub const OK: u8 = 0x00;
    pub const NOT_OK: u8 = 0x01;
    pub const UNKNOWN_SERVICE: u8 = 0x02;
    pub const UNKNOWN_METHOD: u8 = 0x03;
    pub const WRONG_PROTOCOL_VERSION: u8 = 0x07;
    pub const MALFORMED: u8 = 0x09;
    pub const WRONG_MESSAGE_TYPE: u8 = 0x0A;
}

pub mod entry {
    pub const FIND_SERVICE: u8 = 0x00;
    pub const OFFER_SERVICE: u8 = 0x01;
    pub const SUBSCRIBE: u8 = 0x06;
    pub const SUBSCRIBE_ACK: u8 = 0x07;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Header {
    pub service: u16,
    pub method: u16,
    pub client: u16,
    pub session: u16,
    pub protocol_version: u8,
    pub interface_version: u8,
    pub message_type: u8,
    pub return_code: u8,
}

pub fn encode(h: &Header, payload: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(HEADER_LEN + payload.len());
    v.extend_from_slice(&h.service.to_be_bytes());
    v.extend_from_slice(&h.method.to_be_bytes());
    v.extend_from_slice(&(8 + payload.len() as u32).to_be_bytes());
    v.extend_from_slice(&h.client.to_be_bytes());
    v.extend_from_slice(&h.session.to_be_bytes());
    v.extend_from_slice(&[h.protocol_version, h.interface_version, h.message_type, h.return_code]);
    v.extend_from_slice(payload);
    v
}

/// Parse one message. The length field must match the datagram.
pub fn decode(b: &[u8]) -> Option<(Header, &[u8])> {
    if b.len() < HEADER_LEN {
        return None;
    }
    let len = u32::from_be_bytes([b[4], b[5], b[6], b[7]]) as usize;
    if len < 8 || 8 + len > b.len() {
        return None;
    }
    let h = Header {
        service: u16::from_be_bytes([b[0], b[1]]),
        method: u16::from_be_bytes([b[2], b[3]]),
        client: u16::from_be_bytes([b[8], b[9]]),
        session: u16::from_be_bytes([b[10], b[11]]),
        protocol_version: b[12],
        interface_version: b[13],
        message_type: b[14],
        return_code: b[15],
    };
    Some((h, &b[HEADER_LEN..8 + len]))
}

/// One SD entry, as on the wire (type 1 service entries and type 2 eventgroup entries share this view).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub kind: u8,
    pub service: u16,
    pub instance: u16,
    pub major: u8,
    pub ttl: u32,
    /// Minor version for service entries, eventgroup id for eventgroup entries.
    pub eventgroup_or_minor: u32,
    /// Endpoint from the first option run, if any.
    pub endpoint: Option<SocketAddr>,
}

fn is_eventgroup(kind: u8) -> bool {
    kind == entry::SUBSCRIBE || kind == entry::SUBSCRIBE_ACK
}

/// Build an SD message from entries; each entry with an endpoint gets its own IPv4 endpoint option (UDP).
pub fn sd_message(session: u16, entries: &[Entry]) -> Vec<u8> {
    let mut ents = Vec::new();
    let mut opts = Vec::new();
    let mut n_opts = 0u8;
    for e in entries {
        let (idx, num) = match e.endpoint {
            Some(SocketAddr::V4(a)) => {
                opts.extend_from_slice(&[0x00, 0x09, 0x04, 0x00]);
                opts.extend_from_slice(&a.ip().octets());
                opts.extend_from_slice(&[0x00, 0x11]);
                opts.extend_from_slice(&a.port().to_be_bytes());
                n_opts += 1;
                (n_opts - 1, 0x10u8)
            }
            _ => (0, 0),
        };
        ents.push(e.kind);
        ents.extend_from_slice(&[idx, 0, num]);
        ents.extend_from_slice(&e.service.to_be_bytes());
        ents.extend_from_slice(&e.instance.to_be_bytes());
        ents.push(e.major);
        ents.extend_from_slice(&e.ttl.to_be_bytes()[1..]);
        if is_eventgroup(e.kind) {
            ents.extend_from_slice(&[0, 0]);
            ents.extend_from_slice(&(e.eventgroup_or_minor as u16).to_be_bytes());
        } else {
            ents.extend_from_slice(&e.eventgroup_or_minor.to_be_bytes());
        }
    }
    let mut p = vec![0xC0, 0, 0, 0];
    p.extend_from_slice(&(ents.len() as u32).to_be_bytes());
    p.extend(ents);
    p.extend_from_slice(&(opts.len() as u32).to_be_bytes());
    p.extend(opts);
    encode(&Header { service: SD_SERVICE, method: SD_METHOD, client: 0, session, protocol_version: 1, interface_version: 1, message_type: mtype::NOTIFICATION, return_code: 0 }, &p)
}

/// Parse an SD payload into entries with resolved endpoints.
pub fn parse_sd(payload: &[u8]) -> Option<Vec<Entry>> {
    if payload.len() < 12 {
        return None;
    }
    let elen = u32::from_be_bytes([payload[4], payload[5], payload[6], payload[7]]) as usize;
    if elen % 16 != 0 || 8 + elen + 4 > payload.len() {
        return None;
    }
    let ents = &payload[8..8 + elen];
    let olen_at = 8 + elen;
    let olen = u32::from_be_bytes([payload[olen_at], payload[olen_at + 1], payload[olen_at + 2], payload[olen_at + 3]]) as usize;
    let opts_b = payload.get(olen_at + 4..olen_at + 4 + olen)?;
    // options: length(2) type(1) then body
    let mut options = Vec::new();
    let mut i = 0;
    while i + 3 <= opts_b.len() {
        let l = u16::from_be_bytes([opts_b[i], opts_b[i + 1]]) as usize;
        let t = opts_b[i + 2];
        let body = opts_b.get(i + 3..i + 3 + l)?;
        options.push(if t == 0x04 && l == 9 {
            Some(SocketAddr::new(IpAddr::V4(Ipv4Addr::new(body[1], body[2], body[3], body[4])), u16::from_be_bytes([body[7], body[8]])))
        } else {
            None
        });
        i += 3 + l;
    }
    let mut out = Vec::new();
    for e in ents.chunks(16) {
        let (idx1, num1) = (e[1] as usize, (e[3] >> 4) as usize);
        let endpoint = if num1 > 0 { options.get(idx1).copied().flatten() } else { None };
        let ttl = u32::from_be_bytes([0, e[9], e[10], e[11]]);
        let eg = if is_eventgroup(e[0]) { u16::from_be_bytes([e[14], e[15]]) as u32 } else { u32::from_be_bytes([e[12], e[13], e[14], e[15]]) };
        out.push(Entry { kind: e[0], service: u16::from_be_bytes([e[4], e[5]]), instance: u16::from_be_bytes([e[6], e[7]]), major: e[8], ttl, eventgroup_or_minor: eg, endpoint });
    }
    Some(out)
}

#[derive(Debug, Clone)]
struct Subscriber {
    service: u16,
    eventgroup: u16,
    to: SocketAddr,
    until_ms: f64,
}

/// What handling a datagram produced.
#[derive(Debug, Default)]
pub struct Outcome {
    pub replies: Vec<(SocketAddr, Vec<u8>)>,
    pub commands: Vec<Command>,
    pub events: Vec<(Severity, String)>,
    /// Frames the link protection rejected (for the link counters).
    pub rejected: u64,
    pub accepted: u64,
}

pub struct Server {
    pub cfg: SomeIp,
    me: SocketAddr,
    session: u16,
    subs: Vec<Subscriber>,
    next_event_ms: HashMap<(u16, u16), f64>,
    rate: HashMap<IpAddr, (f64, u32, bool)>,
    torque_rx: secoc::Rx,
}

impl Server {
    /// `me` is the address clients should send to (it goes into offers).
    pub fn new(cfg: SomeIp, me: SocketAddr) -> Self {
        Self { cfg, me, session: 0, subs: Vec::new(), next_event_ms: HashMap::new(), rate: HashMap::new(), torque_rx: secoc::Rx::new(0x1201, secoc::DEMO_KEY) }
    }

    fn next_session(&mut self) -> u16 {
        self.session = self.session.wrapping_add(1).max(1);
        self.session
    }

    fn service(&self, id: u16) -> Option<&SomeIpService> {
        self.cfg.services.iter().find(|s| s.id == id)
    }

    pub fn subscriber_count(&self) -> usize {
        self.subs.len()
    }

    /// The periodic offer of every service.
    pub fn offer(&mut self) -> Vec<u8> {
        let me = self.me;
        let entries: Vec<Entry> = self.cfg.services.iter().map(|s| Entry {
            kind: entry::OFFER_SERVICE, service: s.id, instance: 1, major: 1, ttl: TTL_S, eventgroup_or_minor: 0, endpoint: Some(me),
        }).collect();
        let s = self.next_session();
        sd_message(s, &entries)
    }

    /// Handle a datagram on the SD port. `now_ms` is wall-clock time (rates and TTLs are network timing).
    pub fn on_sd(&mut self, from: SocketAddr, msg: &[u8], now_ms: f64, rate_limit: f64) -> Outcome {
        let mut o = Outcome::default();
        // Per-source rate: count in one-second windows.
        let r = self.rate.entry(from.ip()).or_insert((now_ms, 0, false));
        if now_ms - r.0 >= 1000.0 {
            *r = (now_ms, 0, false);
        }
        r.1 += 1;
        if r.1 as f64 > rate_limit {
            if !r.2 {
                r.2 = true;
                o.events.push((Severity::Warn, format!("Gateway rate limit: SOME/IP-SD from {} above {rate_limit} msg/s, throttled", from.ip())));
            }
            o.rejected += 1;
            return o;
        }
        if r.1 == HPC_SD_CAPACITY + 1 {
            o.commands.push(Command::AttackDiscoveryFlood);
            o.events.push((Severity::High, format!("HPC saturated by SOME/IP-SD flood from {} (GW_RATE_LIMIT {rate_limit} is above the HPC's {HPC_SD_CAPACITY} msg/s)", from.ip())));
        }
        let Some((h, p)) = decode(msg) else { return o };
        if h.service != SD_SERVICE || h.method != SD_METHOD {
            return o;
        }
        let Some(entries) = parse_sd(p) else { return o };
        for e in entries {
            match e.kind {
                entry::FIND_SERVICE => {
                    if let Some(s) = self.cfg.services.iter().find(|s| e.service == 0xFFFF || s.id == e.service) {
                        let ent = Entry { kind: entry::OFFER_SERVICE, service: s.id, instance: 1, major: 1, ttl: TTL_S, eventgroup_or_minor: 0, endpoint: Some(self.me) };
                        let sess = self.next_session();
                        o.replies.push((from, sd_message(sess, &[ent])));
                    }
                }
                entry::SUBSCRIBE => {
                    let ok = self.service(e.service).is_some_and(|s| s.eventgroup as u32 == e.eventgroup_or_minor && !s.events.is_empty());
                    let to = e.endpoint.unwrap_or(from);
                    self.subs.retain(|s| !(s.service == e.service && s.eventgroup as u32 == e.eventgroup_or_minor && s.to == to));
                    if ok && e.ttl > 0 {
                        self.subs.push(Subscriber { service: e.service, eventgroup: e.eventgroup_or_minor as u16, to, until_ms: now_ms + e.ttl as f64 * 1000.0 });
                    }
                    // TTL 0 in the ack is a negative acknowledgement.
                    let ack = Entry { kind: entry::SUBSCRIBE_ACK, service: e.service, instance: e.instance, major: e.major, ttl: if ok { e.ttl } else { 0 }, eventgroup_or_minor: e.eventgroup_or_minor, endpoint: None };
                    let sess = self.next_session();
                    o.replies.push((from, sd_message(sess, &[ack])));
                }
                _ => {}
            }
        }
        o
    }

    /// Handle a request on the service port. `protected`: the link's protection (SecOC here) is on.
    pub fn on_request(&mut self, from: SocketAddr, msg: &[u8], protected: bool, ids_sensitivity: f64) -> Outcome {
        let mut o = Outcome::default();
        let Some((h, payload)) = decode(msg) else { return o };
        let error = |code: u8| encode(&Header { message_type: mtype::ERROR, return_code: code, ..h.clone() }, &[]);
        let wants_reply = h.message_type == mtype::REQUEST;
        if h.protocol_version != 1 {
            if wants_reply {
                o.replies.push((from, error(rc::WRONG_PROTOCOL_VERSION)));
            }
            return o;
        }
        let Some(svc) = self.service(h.service).cloned() else {
            if wants_reply {
                o.replies.push((from, error(rc::UNKNOWN_SERVICE)));
            }
            return o;
        };
        let Some(m) = svc.methods.iter().find(|m| m.id == h.method).cloned() else {
            if wants_reply {
                o.replies.push((from, error(rc::UNKNOWN_METHOD)));
            }
            return o;
        };
        if h.message_type != mtype::REQUEST && h.message_type != mtype::REQUEST_NO_RETURN {
            return o;
        }
        let len = m.fields.iter().map(|f| f.start_byte + f.bytes).max().unwrap_or(0);
        let body: Vec<u8> = if m.secoc && protected {
            if payload.len() < len + secoc::OVERHEAD {
                o.rejected += 1;
                o.events.push((Severity::Warn, format!("SOME/IP {}.{} from {} without SecOC tag, dropped", svc.name, m.name, from.ip())));
                if wants_reply {
                    o.replies.push((from, error(rc::NOT_OK)));
                }
                return o;
            }
            match self.torque_rx.verify(&payload[..len + secoc::OVERHEAD]) {
                Ok(p) => p,
                Err(e) => {
                    o.rejected += 1;
                    o.events.push((Severity::Warn, format!("SecOC check failed ({e:?}) on SOME/IP {}.{} from {}, dropped", svc.name, m.name, from.ip())));
                    if wants_reply {
                        o.replies.push((from, error(rc::NOT_OK)));
                    }
                    return o;
                }
            }
        } else {
            if payload.len() < len {
                if wants_reply {
                    o.replies.push((from, error(rc::MALFORMED)));
                }
                return o;
            }
            payload[..len].to_vec()
        };
        o.accepted += 1;
        // Decode with the CAN layout helpers (same field structure).
        let as_msg = spec_model::CanMessage { id: 0, name: m.name.clone(), sender: "hpc".into(), link: self.cfg.link.clone(), cycle_ms: 0, direction: "rx".into(), signals: m.fields.clone() };
        let vals = can::decode(&as_msg, &body);
        let rear = vals.iter().find(|(n, _)| n == "TorqueRear").and_then(|(_, v)| *v).unwrap_or(0.0);
        if rear > 0.0 {
            o.commands.push(Command::InjectedTorque { nm: rear });
            let detected = ids_sensitivity >= 2.0;
            o.events.push(if detected {
                (Severity::High, format!("Plausibility: {rear:.0} Nm rear torque request over SOME/IP from {} without pedal input", from.ip()))
            } else {
                (Severity::Info, format!("SOME/IP torque request from {} accepted. IDS sensitivity too low to flag it", from.ip()))
            });
        }
        if wants_reply {
            o.replies.push((from, encode(&Header { message_type: mtype::RESPONSE, return_code: rc::OK, ..h }, &[])));
        }
        o
    }

    /// Notifications due for every live subscription. Event cycles run on vehicle time (`now_ms`); subscription lifetimes,
    /// like all discovery timing, run on wall-clock time (`wall_ms`), so a fast simulation does not expire clients.
    pub fn events_due(&mut self, tw: &Twin, now_ms: f64, wall_ms: f64) -> Vec<(SocketAddr, Vec<u8>)> {
        self.subs.retain(|s| s.until_ms > wall_ms);
        let mut out = Vec::new();
        let services = self.cfg.services.clone();
        for svc in &services {
            for ev in &svc.events {
                let k = (svc.id, ev.id);
                let due = *self.next_event_ms.get(&k).unwrap_or(&0.0);
                if now_ms + 1e-9 < due {
                    continue;
                }
                self.next_event_ms.insert(k, due.max(now_ms - ev.cycle_ms as f64) + ev.cycle_ms as f64);
                let targets: Vec<SocketAddr> = self.subs.iter().filter(|s| s.service == svc.id && s.eventgroup == svc.eventgroup).map(|s| s.to).collect();
                if targets.is_empty() {
                    continue;
                }
                let as_msg = spec_model::CanMessage { id: 0, name: ev.name.clone(), sender: "hpc".into(), link: self.cfg.link.clone(), cycle_ms: ev.cycle_ms, direction: "tx".into(), signals: ev.fields.clone() };
                let payload = can::encode(&as_msg, tw);
                let sess = self.next_session();
                let msg = encode(&Header { service: svc.id, method: ev.id, client: 0, session: sess, protocol_version: 1, interface_version: 1, message_type: mtype::NOTIFICATION, return_code: 0 }, &payload);
                for t in targets {
                    out.push((t, msg.clone()));
                }
            }
        }
        out
    }
}

/// Current GW_RATE_LIMIT and IDS sensitivity from the twin's calibration.
pub fn limits(tw: &Twin) -> (f64, f64) {
    (tw.p.get(Key::GW_RATE_LIMIT), tw.p.get(Key::HPC_IDS_SENS))
}
