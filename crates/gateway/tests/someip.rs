use gateway::someip::{self, entry, mtype, rc, Entry, Header, Server, HPC_SD_CAPACITY};
use std::net::SocketAddr;
use twin_core::rng::Rng;
use twin_core::Twin;
use twin_sim::Command;

fn spec() -> spec_model::SomeIp {
    gateway::spec().someip.clone()
}
fn me() -> SocketAddr {
    "10.0.0.10:30509".parse().unwrap()
}
fn client() -> SocketAddr {
    "10.0.0.99:40000".parse().unwrap()
}

fn subscribe(service: u16, eg: u32, ttl: u32, to: SocketAddr) -> Vec<u8> {
    someip::sd_message(7, &[Entry { kind: entry::SUBSCRIBE, service, instance: 1, major: 1, ttl, eventgroup_or_minor: eg, endpoint: Some(to) }])
}

fn sd_entries(msg: &[u8]) -> Vec<Entry> {
    let (h, p) = someip::decode(msg).unwrap();
    assert_eq!((h.service, h.method, h.message_type), (0xFFFF, 0x8100, mtype::NOTIFICATION));
    someip::parse_sd(p).unwrap()
}

#[test]
fn header_and_sd_roundtrip() {
    let h = Header { service: 0x1201, method: 1, client: 0x1234, session: 9, protocol_version: 1, interface_version: 1, message_type: mtype::REQUEST, return_code: 0 };
    let m = someip::encode(&h, &[1, 2, 3]);
    assert_eq!(&m[4..8], &11u32.to_be_bytes(), "length counts the 8 header bytes after it");
    let (h2, p) = someip::decode(&m).unwrap();
    assert_eq!((h2, p), (h, &[1u8, 2, 3][..]));
    assert!(someip::decode(&m[..10]).is_none());
    let mut bad = m.clone();
    bad[7] = 200;
    assert!(someip::decode(&bad).is_none(), "length beyond the datagram");
    let e = Entry { kind: entry::SUBSCRIBE, service: 0x1101, instance: 1, major: 1, ttl: 3, eventgroup_or_minor: 1, endpoint: Some(client()) };
    let f = Entry { kind: entry::OFFER_SERVICE, service: 0x1701, instance: 1, major: 1, ttl: 3, eventgroup_or_minor: 0, endpoint: None };
    assert_eq!(sd_entries(&someip::sd_message(1, &[e.clone(), f.clone()])), vec![e, f]);
}

#[test]
fn offers_list_every_service_at_our_endpoint_and_find_is_answered() {
    let mut s = Server::new(spec(), me());
    let offers = sd_entries(&s.offer());
    let ids: Vec<u16> = offers.iter().map(|e| e.service).collect();
    assert_eq!(ids, vec![0x1101, 0x1202, 0x1701, 0x1201]);
    assert!(offers.iter().all(|e| e.kind == entry::OFFER_SERVICE && e.endpoint == Some(me()) && e.ttl > 0));
    let find = someip::sd_message(1, &[Entry { kind: entry::FIND_SERVICE, service: 0x1701, instance: 0xFFFF, major: 0xFF, ttl: 3, eventgroup_or_minor: 0xFFFF_FFFF, endpoint: None }]);
    let o = s.on_sd(client(), &find, 0.0, 2000.0);
    assert_eq!(o.replies.len(), 1);
    assert_eq!(sd_entries(&o.replies[0].1)[0].service, 0x1701);
}

#[test]
fn subscriptions_are_acked_nacked_and_expire() {
    let mut s = Server::new(spec(), me());
    let tw = Twin::new(1);
    let o = s.on_sd(client(), &subscribe(0x1101, 1, 3, client()), 0.0, 2000.0);
    let ack = &sd_entries(&o.replies[0].1)[0];
    assert_eq!((ack.kind, ack.ttl), (entry::SUBSCRIBE_ACK, 3));
    assert_eq!(s.subscriber_count(), 1);
    // wrong eventgroup and an unknown service are negatively acknowledged (TTL 0)
    for (svc, eg) in [(0x1101, 9), (0x4242, 1), (0x1201, 1)] {
        let o = s.on_sd(client(), &subscribe(svc, eg, 3, client()), 0.0, 2000.0);
        assert_eq!(sd_entries(&o.replies[0].1)[0].ttl, 0, "service {svc:#x} eventgroup {eg}");
    }
    assert_eq!(s.subscriber_count(), 1);
    assert!(!s.events_due(&tw, 100.0, 100.0).is_empty());
    assert!(s.events_due(&tw, 3100.0, 3100.0).is_empty(), "the subscription lapses after its TTL");
    assert_eq!(s.subscriber_count(), 0);
    // stop-subscribe (TTL 0) removes at once
    s.on_sd(client(), &subscribe(0x1101, 1, 3, client()), 4000.0, 2000.0);
    s.on_sd(client(), &subscribe(0x1101, 1, 0, client()), 4001.0, 2000.0);
    assert_eq!(s.subscriber_count(), 0);
}

#[test]
fn events_carry_the_twins_values_at_their_cycle() {
    let mut s = Server::new(spec(), me());
    let mut tw = Twin::new(1);
    for _ in 0..3000 {
        tw.step(0.02);
    }
    s.on_sd(client(), &subscribe(0x1101, 1, 10, client()), 0.0, 2000.0);
    s.on_sd(client(), &subscribe(0x1202, 1, 10, client()), 0.0, 2000.0);
    let ev = s.events_due(&tw, 0.0, 0.0);
    assert_eq!(ev.len(), 3, "battery status plus front and rear motor status");
    let (h, p) = someip::decode(&ev.iter().find(|(_, m)| m[0..2] == [0x11, 0x01]).unwrap().1).unwrap();
    assert_eq!((h.method, h.message_type), (0x8001, mtype::NOTIFICATION));
    let soc = u16::from_be_bytes([p[0], p[1]]) as f64 * 0.01;
    let volts = u16::from_be_bytes([p[2], p[3]]) as f64 * 0.1;
    assert!((soc - tw.s.soc_shown * 100.0).abs() < 0.01 && (volts - tw.s.v_pack).abs() < 0.1);
    assert!(s.events_due(&tw, 50.0, 50.0).is_empty(), "nothing before the 100 ms cycle");
    assert_eq!(s.events_due(&tw, 100.0, 100.0).len(), 3);
}

fn torque_request(nm_rear: f64, secoc_tx: Option<&mut secoc_core::Tx>, mt: u8) -> Vec<u8> {
    let mut body = vec![0u8; 4];
    body[2..4].copy_from_slice(&((nm_rear * 10.0) as i16).to_be_bytes());
    let payload = match secoc_tx {
        Some(tx) => {
            let mut out = vec![0u8; 4 + secoc_core::OVERHEAD];
            tx.protect_into(&body, &mut out).unwrap();
            out
        }
        None => body,
    };
    someip::encode(&Header { service: 0x1201, method: 1, client: 0x0120, session: 1, protocol_version: 1, interface_version: 1, message_type: mt, return_code: 0 }, &payload)
}

#[test]
fn the_torque_method_needs_secoc_while_protected() {
    let mut s = Server::new(spec(), me());
    // no tag
    let o = s.on_request(client(), &torque_request(400.0, None, mtype::REQUEST), true, 3.0);
    assert!(o.commands.is_empty() && o.rejected == 1);
    assert_eq!(someip::decode(&o.replies[0].1).unwrap().0.return_code, rc::NOT_OK);
    // forged tag
    let mut evil = secoc_core::Tx::new(0x1201, *b"attacker-key-000");
    let o = s.on_request(client(), &torque_request(400.0, Some(&mut evil), mtype::REQUEST_NO_RETURN), true, 3.0);
    assert!(o.commands.is_empty() && o.rejected == 1 && o.replies.is_empty());
    // valid tag (a key holder: the real VCU, or an attacker who stole the key)
    let mut tx = secoc_core::Tx::new(0x1201, secoc_core::DEMO_KEY);
    let good = torque_request(400.0, Some(&mut tx), mtype::REQUEST);
    let o = s.on_request(client(), &good, true, 3.0);
    assert_eq!(o.commands, vec![Command::InjectedTorque { nm: 400.0 }]);
    assert_eq!(someip::decode(&o.replies[0].1).unwrap().0.message_type, mtype::RESPONSE);
    // replay of the same valid frame
    let o = s.on_request(client(), &good, true, 3.0);
    assert!(o.commands.is_empty() && o.rejected == 1);
    // protection off: anything well formed lands, and the IDS sensitivity decides whether it is flagged
    let o = s.on_request(client(), &torque_request(250.0, None, mtype::REQUEST_NO_RETURN), false, 1.0);
    assert_eq!(o.commands, vec![Command::InjectedTorque { nm: 250.0 }]);
    assert!(o.events.iter().all(|(sev, _)| *sev == twin_core::Severity::Info), "sensitivity 1 does not flag it");
}

#[test]
fn unknown_services_methods_and_versions_get_errors_only_when_a_reply_is_expected() {
    let mut s = Server::new(spec(), me());
    let req = |service, method, mt, pv| someip::encode(&Header { service, method, client: 1, session: 1, protocol_version: pv, interface_version: 1, message_type: mt, return_code: 0 }, &[0; 4]);
    let code = |o: &someip::Outcome| someip::decode(&o.replies[0].1).unwrap().0.return_code;
    assert_eq!(code(&s.on_request(client(), &req(0x4242, 1, mtype::REQUEST, 1), false, 3.0)), rc::UNKNOWN_SERVICE);
    assert_eq!(code(&s.on_request(client(), &req(0x1201, 9, mtype::REQUEST, 1), false, 3.0)), rc::UNKNOWN_METHOD);
    assert_eq!(code(&s.on_request(client(), &req(0x1201, 1, mtype::REQUEST, 2), false, 3.0)), rc::WRONG_PROTOCOL_VERSION);
    assert!(s.on_request(client(), &req(0x4242, 1, mtype::REQUEST_NO_RETURN, 1), false, 3.0).replies.is_empty());
}

#[test]
fn discovery_floods_are_throttled_or_saturate_the_hpc_depending_on_the_rate_limit() {
    let find = someip::sd_message(1, &[Entry { kind: entry::FIND_SERVICE, service: 0xFFFF, instance: 0xFFFF, major: 0xFF, ttl: 3, eventgroup_or_minor: 0, endpoint: None }]);
    // limit 2000 (default): the 2001st message within a second is dropped; one warning per window
    let mut s = Server::new(spec(), me());
    let (mut rejected, mut warnings, mut floods) = (0, 0, 0);
    for i in 0..2500 {
        let o = s.on_sd(client(), &find, i as f64 * 0.3, 2000.0);
        rejected += o.rejected;
        warnings += o.events.iter().filter(|(_, m)| m.contains("throttled")).count();
        floods += o.commands.len();
    }
    assert_eq!((rejected, warnings), (500, 1));
    assert_eq!(floods, 1, "between 1000 and 2000 msg/s the HPC still saturates once");
    // limit 500: throttled before the HPC is reached
    let mut s = Server::new(spec(), me());
    let floods: usize = (0..2500).map(|i| s.on_sd(client(), &find, i as f64 * 0.3, 500.0).commands.len()).sum();
    assert_eq!(floods, 0);
    // another source is counted separately, and the window resets after a second
    let mut s = Server::new(spec(), me());
    for i in 0..(HPC_SD_CAPACITY + 10) {
        s.on_sd(client(), &find, i as f64 * 0.1, 10_000.0);
    }
    let other: SocketAddr = "10.0.0.98:1".parse().unwrap();
    assert!(s.on_sd(other, &find, 200.0, 10_000.0).commands.is_empty());
    assert!(s.on_sd(client(), &find, 1500.0, 10_000.0).commands.is_empty());
}

#[test]
fn garbage_never_panics_the_someip_server() {
    let mut r = Rng::new(11);
    let mut s = Server::new(spec(), me());
    let tw = Twin::new(1);
    for i in 0..100_000 {
        let n = (r.next_u64() % 64) as usize;
        let mut b: Vec<u8> = (0..n).map(|_| r.next_u64() as u8).collect();
        if b.len() >= 16 && i % 2 == 0 {
            b[0] = 0xFF;
            b[1] = 0xFF;
            b[2] = 0x81;
            b[3] = 0x00;
        }
        let _ = s.on_sd(client(), &b, i as f64, 1e9);
        let _ = s.on_request(client(), &b, i % 3 == 0, 3.0);
        if i % 1000 == 0 {
            let _ = s.events_due(&tw, i as f64, i as f64);
        }
    }
}
