//! Seeded fuzzing of every parser and state machine that faces the network. No panics, well-formed responses, and
//! nothing unauthenticated or out of range gets through. Deterministic: the same seed finds the same things.
use gateway::doip::{self, ptype, DiagResult, DiagTarget, Entity, Parsed, Session};
use gateway::hil::HilRx;
use gateway::secoc::{self, Rx};
use gateway::uds::UdsServer;
use gateway::xcp::Slave;
use twin_core::rng::Rng;
use twin_core::spec::{COMPONENTS, PARAMS};
use twin_sim::{apply, Command, Sim};

fn bytes(r: &mut Rng, max: usize) -> Vec<u8> {
    let n = (r.next_u64() % (max as u64 + 1)) as usize;
    (0..n).map(|_| r.next_u64() as u8).collect()
}

#[test]
fn uds_survives_random_requests_and_answers_well_formed() {
    let mut r = Rng::new(0xF00D);
    let mut sim = Sim::new(1, 0.02);
    sim.run_ticks(500);
    let mut uds = UdsServer::new(gateway::spec(), 1);
    // bias towards real service ids so the deeper code paths run
    const SIDS: [u8; 12] = [0x10, 0x11, 0x14, 0x19, 0x22, 0x27, 0x29, 0x2E, 0x31, 0x3E, 0x85, 0x99];
    let mut positive = 0u32;
    for i in 0..200_000u32 {
        let ecu = COMPONENTS[(r.next_u64() % COMPONENTS.len() as u64) as usize].id;
        let mut q = bytes(&mut r, 10);
        if !q.is_empty() && r.next_u64() % 4 != 0 {
            q[0] = SIDS[(r.next_u64() % SIDS.len() as u64) as usize];
        }
        if i % 5000 == 0 {
            sim.run_ticks(100); // let virtual time pass so lockouts expire
        }
        let resp = uds.request(&mut sim, ecu, &q);
        match (&resp, q.first()) {
            (None, _) => {}
            (Some(x), Some(&sid)) => {
                assert!(!x.is_empty());
                if x[0] == 0x7F {
                    assert_eq!((x.len(), x[1]), (3, sid), "negative response shape for {q:02X?}: {x:02X?}");
                    assert!(x[2] != 0, "NRC 0 is not a thing");
                } else {
                    assert_eq!(x[0], sid.wrapping_add(0x40), "positive SID for {q:02X?}: {x:02X?}");
                    positive += 1;
                }
            }
            (Some(_), None) => panic!("empty request must not be answered"),
        }
    }
    assert!(positive > 2000, "the fuzzer must reach positive paths too ({positive})");
    assert!(uds.request(&mut sim, "no-such-ecu", &[0x3E, 0]).is_none());
}

#[test]
fn uds_never_unlocks_without_the_key_even_under_fuzzing() {
    let mut r = Rng::new(42);
    let mut sim = Sim::new(1, 0.02);
    let mut uds = UdsServer::new(gateway::spec(), 1);
    uds.request(&mut sim, "bms", &[0x10, 0x03]);
    let mut writes_accepted = 0;
    for i in 0..50_000u32 {
        // random key attempts: 32-bit space, chance of a hit is negligible, and the lockout makes it harder still
        let seed = uds.request(&mut sim, "bms", &[0x27, 1]);
        if let Some(s) = seed {
            if s.len() == 6 {
                let k = (r.next_u64() as u32).to_be_bytes();
                uds.request(&mut sim, "bms", &[&[0x27u8, 2][..], &k].concat());
            }
        }
        if let Some(w) = uds.request(&mut sim, "bms", &[0x2E, 0xF1, 0x98, 1]) {
            if w[0] == 0x6E {
                writes_accepted += 1;
            }
        }
        if i % 40 == 0 {
            sim.run_ticks(60);
        }
    }
    assert_eq!(writes_accepted, 0, "a guess of the 32-bit key must essentially never succeed");
    assert!(sim.twin.events.iter().any(|e| e.msg.contains("Repeated invalid SecurityAccess")));
}

struct Null;
impl DiagTarget for Null {
    fn diag(&mut self, _: u16, ta: u16, uds: &[u8]) -> DiagResult {
        if ta == 0x1000 { DiagResult::Response(uds.to_vec()) } else if ta & 1 == 0 { DiagResult::NoResponse } else { DiagResult::UnknownTarget }
    }
}

#[test]
fn doip_parser_and_session_survive_garbage_and_produce_valid_frames() {
    let mut r = Rng::new(7);
    let e = Entity::default();
    for _ in 0..100_000 {
        // arbitrary bytes into the framer
        let b = bytes(&mut r, 40);
        let _ = doip::parse(&b);
        // well-formed headers around random payloads of random types
        let types = [ptype::VEHICLE_ID_REQ, ptype::ROUTING_REQ, ptype::ALIVE_REQ, ptype::ALIVE_RES, ptype::POWER_REQ, ptype::STATUS_REQ, ptype::DIAG, 0x1234, 0xFFFF];
        let t = types[(r.next_u64() % types.len() as u64) as usize];
        let payload = bytes(&mut r, 24);
        let mut s = Session::default();
        if r.next_u64() % 2 == 0 {
            s.handle(&e, ptype::ROUTING_REQ, &[0x0E, 0x80, 0, 0, 0, 0, 0], &mut Null);
        }
        for f in s.handle(&e, t, &payload, &mut Null) {
            match doip::parse(&f) {
                Parsed::Frame { consumed, .. } => assert_eq!(consumed, f.len()),
                other => panic!("session produced an unparseable frame {other:?} for type {t:04X}"),
            }
        }
    }
}

#[test]
fn xcp_survives_random_packets_and_never_writes_out_of_range() {
    let mut r = Rng::new(99);
    let mut sim = Sim::new(1, 0.02);
    let spec = gateway::spec();
    let mut x = Slave::default();
    x.handle(&mut sim, &spec, &[0xFF, 0]);
    for _ in 0..200_000 {
        let mut p = bytes(&mut r, 24);
        if p.is_empty() {
            continue;
        }
        const CMDS: [u8; 9] = [0xFF, 0xFE, 0xFA, 0xF6, 0xF5, 0xF4, 0xF0, 0xED, 0x77];
        if r.next_u64() % 4 != 0 {
            p[0] = CMDS[(r.next_u64() % CMDS.len() as u64) as usize];
        }
        if let Some(resp) = x.handle(&mut sim, &spec, &p) {
            assert!(resp[0] == 0xFF || resp[0] == 0xFE, "{p:02X?} -> {resp:02X?}");
            if resp[0] == 0xFE {
                assert_eq!(resp.len(), 2);
            }
        }
        if !x.connected() {
            x.handle(&mut sim, &spec, &[0xFF, 0]);
        }
    }
    for p in PARAMS.iter() {
        let v = sim.twin.p.get(p.key);
        assert!(v >= p.min && v <= p.max && v.is_finite(), "{} escaped its range: {v}", p.name);
    }
}

#[test]
fn secoc_and_the_hil_receiver_accept_nothing_that_is_random() {
    let mut r = Rng::new(5);
    let mut rx = Rx::new(0x1B0, secoc::DEMO_KEY);
    let spec = gateway::spec();
    let mut hil = HilRx::new(&spec);
    let mut accepted = 0;
    for i in 0..100_000 {
        let f = bytes(&mut r, 16);
        if rx.verify(&f).is_ok() {
            accepted += 1;
        }
        // the receiver must also cope with garbage on the right id, protected or not
        if let Ok(Command::BmsLimits { dis_a, chg_a }) = hil.on_frame(0x1B0, &f, i as f64, i % 2 == 0) {
            assert!(dis_a >= 0.0 && dis_a <= 2000.0 && chg_a >= 0.0 && chg_a <= 2000.0, "implausible limits got through: {dis_a} {chg_a}");
            assert!(i % 2 == 1, "a protected link accepted unauthenticated data");
        }
    }
    assert_eq!(accepted, 0, "a 24-bit MAC makes a random hit about 1 in 16 million; none in 100k tries");
}

#[test]
fn commands_with_hostile_values_never_panic_or_escape_the_calibration_ranges() {
    let mut r = Rng::new(3);
    let mut tw = twin_core::Twin::new(1);
    let hostile = [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -1e300, 1e300, 0.0, -0.0, 5e-324];
    for i in 0..20_000 {
        let p = &PARAMS[(r.next_u64() % PARAMS.len() as u64) as usize];
        let v = if i % 3 == 0 { hostile[(r.next_u64() % hostile.len() as u64) as usize] } else { (r.next_f64() - 0.3) * p.max * 3.0 };
        let _ = apply(&mut tw, &Command::Param { name: p.name.to_string(), value: v });
        let _ = apply(&mut tw, &Command::Drive { thr: v, brk: -v, steer: v });
        if i % 100 == 0 {
            for _ in 0..50 {
                tw.step(0.02);
            }
        }
    }
    for p in PARAMS.iter() {
        let v = tw.p.get(p.key);
        assert!(v >= p.min && v <= p.max && v.is_finite(), "{} = {v}", p.name);
    }
}
