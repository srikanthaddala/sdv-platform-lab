//! The Rust UDS server must answer exactly like the Phase 1 JavaScript one (run unmodified inside `boa`).
//! Random material (seeds, challenges) is the only thing allowed to differ; keys are derived from each side's own seed.
use boa_engine::{Context, Source};
use gateway::uds::UdsServer;
use twin_core::spec::COMPONENTS;
use twin_sim::{Command, Sim};

const JS: &str = include_str!("../../../tests/reference/phase1_model.js");
const DT: f64 = 0.02;

struct Pair {
    js: Context,
    sim: Sim,
    uds: UdsServer,
    now_ms: f64,
}

fn js_eval(c: &mut Context, code: &str) -> String {
    c.eval(Source::from_bytes(code)).unwrap_or_else(|e| panic!("js `{code}`: {e}")).to_string(c).unwrap().to_std_string_escaped()
}

impl Pair {
    fn new(setup_js: &str, setup_rs: impl Fn(&mut Sim)) -> Self {
        let comp = COMPONENTS.iter().map(|c| format!("{}:{{sn:{:?},n:{:?},la:{}}}", c.id, c.sn, c.name, c.la)).collect::<Vec<_>>().join(",");
        let mut js = Context::default();
        js_eval(&mut js, &format!("globalThis.__COMP={{{comp}}}; 0"));
        js.eval(Source::from_bytes(JS)).unwrap();
        // Same 30 s of driving on both sides so live DIDs carry real values.
        js_eval(&mut js, &format!("__stepN('cycle', {}, {DT}, {setup_js:?}); 0", (30.0 / DT) as usize));
        let mut sim = Sim::new(1, DT);
        setup_rs(&mut sim);
        sim.run_ticks((30.0 / DT) as u64);
        Self { js, sim, uds: UdsServer::new(gateway::spec(), 1), now_ms: 0.0 }
    }

    fn advance(&mut self, secs: f64) {
        let n = (secs / DT) as usize;
        js_eval(&mut self.js, &format!("__stepN('cycle', {n}, {DT}, ''); 0"));
        self.sim.run_ticks(n as u64);
    }

    fn sync_time(&mut self) {
        self.now_ms = self.sim.time() * 1000.0;
        js_eval(&mut self.js, &format!("globalThis.__NOW={}; 0", self.now_ms));
    }

    fn both(&mut self, ecu: &str, q: &[u8]) -> (Option<Vec<u8>>, Option<Vec<u8>>) {
        self.sync_time();
        let list = q.iter().map(|b| b.to_string()).collect::<Vec<_>>().join(",");
        let j = js_eval(&mut self.js, &format!("__uds('{ecu}', [{list}])"));
        let js: Option<Vec<u8>> = serde_json::from_str::<Option<Vec<u8>>>(&j).unwrap();
        let rs = self.uds.request(&mut self.sim, ecu, q);
        (js, rs)
    }

    /// Same request on both; the responses must be identical.
    fn same(&mut self, ecu: &str, q: &[u8]) -> Option<Vec<u8>> {
        let (j, r) = self.both(ecu, q);
        assert_eq!(r, j, "{ecu} {q:02X?}: rust {r:02X?} vs js {j:02X?}");
        r
    }

    /// Request a seed on both sides; the shape must match, each side keeps its own seed.
    fn seeds(&mut self, ecu: &str) -> (Option<u32>, Option<u32>) {
        let (j, r) = self.both(ecu, &[0x27, 1]);
        let seed = |x: &Option<Vec<u8>>| match x {
            Some(v) if v.len() == 6 && v[0] == 0x67 => Some(u32::from_be_bytes([v[2], v[3], v[4], v[5]])),
            Some(v) => {
                assert_eq!(v.len(), 3, "unexpected seed response {v:02X?}");
                None
            }
            None => None,
        };
        let (sj, sr) = (seed(&j), seed(&r));
        assert_eq!(sj.is_some(), sr.is_some(), "seed vs no seed: js {j:02X?} rust {r:02X?}");
        if sj.is_none() {
            assert_eq!(j, r, "negative response to 27 01");
        }
        (sj, sr)
    }

    fn send_key(&mut self, ecu: &str, js_seed: Option<u32>, rs_seed: Option<u32>, valid: bool) -> Option<Vec<u8>> {
        let xor = twin_core::spec::UDS_DEMO_KEY_XOR;
        let k = |s: Option<u32>| match (s, valid) {
            (Some(s), true) => s ^ xor,
            (Some(s), false) => (s ^ xor) ^ 0x1234,
            (None, _) => 0xDEADBEEF,
        };
        self.sync_time();
        let kj = k(js_seed).to_be_bytes();
        let kr = k(rs_seed).to_be_bytes();
        let qj = [vec![0x27u8, 2], kj.to_vec()].concat();
        let qr = [vec![0x27u8, 2], kr.to_vec()].concat();
        let j = js_eval(&mut self.js, &format!("__uds('{ecu}', {:?})", qj));
        let js: Option<Vec<u8>> = serde_json::from_str(&j).unwrap();
        let rs = self.uds.request(&mut self.sim, ecu, &qr);
        assert_eq!(rs, js, "{ecu} key: rust {rs:02X?} vs js {js:02X?}");
        rs
    }
}

fn ecus() -> Vec<&'static str> {
    COMPONENTS.iter().map(|c| c.id).collect()
}

#[test]
fn identification_and_live_data_match_for_every_ecu() {
    let mut p = Pair::new("", |_| {});
    for ecu in ecus() {
        for did in [0xF190u16, 0xF18C, 0xF195, 0xF187, 0x4001, 0x4002, 0x4003, 0x4101, 0x4102, 0x4103, 0x4201, 0x4202, 0x4301, 0x4401, 0x4501, 0x9999] {
            p.same(ecu, &[0x22, (did >> 8) as u8, did as u8]);
        }
    }
}

#[test]
fn session_control_and_reset_match() {
    let mut p = Pair::new("", |_| {});
    for q in [&[0x10u8, 0x03][..], &[0x10, 0x02], &[0x10, 0x01], &[0x10, 0x05], &[0x10], &[0x10, 0x03, 0x00], &[0x3E, 0x00], &[0x11, 0x01], &[0x11], &[0x99], &[0x22], &[0x22, 0xF1]] {
        p.same("vcu", q);
    }
    p.same("bms", &[0x10, 0x03]);
    p.same("bms", &[0x10, 0x02]); // programming from extended is allowed
    p.same("bms", &[0x10, 0x03]);
    p.same("esc", &[0x10, 0x02]); // programming from default is not
}

#[test]
fn security_access_flow_lockout_and_recovery_match() {
    let mut p = Pair::new("", |_| {});
    p.same("bms", &[0x27, 1]); // default session: not supported
    p.same("bms", &[0x10, 0x03]);
    p.same("bms", &[0x2E, 0xF1, 0x98, 0x01, 0x02]); // locked
    // wrong key, wrong key, third wrong key locks out
    for _ in 0..3 {
        let (sj, sr) = p.seeds("bms");
        p.send_key("bms", sj, sr, false);
    }
    // inside the 10 s lockout everything is refused
    let (sj, sr) = p.seeds("bms");
    assert!(sj.is_none() && sr.is_none());
    p.advance(5.0);
    p.seeds("bms");
    p.advance(6.0);
    // lockout over
    let (sj, sr) = p.seeds("bms");
    assert!(sj.is_some() && sr.is_some());
    p.send_key("bms", sj, sr, true);
    p.same("bms", &[0x27, 1]); // already unlocked: zero seed
    p.same("bms", &[0x2E, 0xF1, 0x98, 0x01, 0x02]); // write allowed now
    p.same("bms", &[0x2E, 0xF1, 0x90, 0x01]); // wrong DID
    p.same("bms", &[0x2E, 0xF1]); // too short
    p.same("bms", &[0x27, 2]); // wrong length
    p.same("bms", &[0x27, 9]); // bad sub-function
    p.same("bms", &[0x10, 0x01]); // back to default drops the unlock
    p.same("bms", &[0x2E, 0xF1, 0x98, 0x01]);
}

#[test]
fn key_without_a_seed_is_a_sequence_error_in_both() {
    let mut p = Pair::new("", |_| {});
    p.same("mcuf", &[0x10, 0x03]);
    p.send_key("mcuf", None, None, true);
}

#[test]
fn authentication_0x29_matches() {
    let mut p = Pair::new("", |_| {});
    p.same("gw", &[0x29, 1]); // default session
    p.same("gw", &[0x10, 0x03]);
    p.same("gw", &[0x29, 3, 0, 0x40]); // proof before challenge
    let (j, r) = p.both("gw", &[0x29, 1, 0, 0, 0x01, 0x2C]);
    assert_eq!(j.as_ref().unwrap()[..5], r.as_ref().unwrap()[..5]);
    assert_eq!(j.unwrap().len(), r.unwrap().len());
    p.same("gw", &[0x29, 3, 0, 0x40]);
    p.same("gw", &[0x29, 7]);
    p.same("gw", &[0x2E, 0xF1, 0x98, 0x01]); // authenticated counts as unlocked
}

#[test]
fn dtc_reading_masks_and_clearing_match() {
    let setup_js = "F.wss=true; F.invOC=true; F.cellHot=true; P.TMS_PUMP_DUTY=10;";
    let mut p = Pair::new(setup_js, |s| {
        s.command(Command::Fault { key: "wss".into(), on: true }).unwrap();
        s.command(Command::Fault { key: "inv_oc".into(), on: true }).unwrap();
        s.command(Command::Fault { key: "cell_hot".into(), on: true }).unwrap();
        s.command(Command::Param { name: "TMS_PUMP_DUTY".into(), value: 10.0 }).unwrap();
    });
    for ecu in ecus() {
        for q in [&[0x19u8, 0x02, 0xFF][..], &[0x19, 0x02, 0x08], &[0x19, 0x02, 0x01], &[0x19, 0x02], &[0x19, 0x01], &[0x19, 0x07]] {
            p.same(ecu, q);
        }
    }
    // Heal wss and clear: the stored DTC goes, the active ones stay, on both sides.
    js_eval(&mut p.js, "F.wss=false; 0");
    p.sim.command(Command::Fault { key: "wss".into(), on: false }).unwrap();
    p.advance(1.0);
    p.same("esc", &[0x19, 0x02, 0xFF]);
    p.same("esc", &[0x14, 0xFF, 0xFF, 0xFF]);
    p.same("esc", &[0x19, 0x02, 0xFF]);
    p.same("mcur", &[0x14, 0xFF, 0xFF, 0xFF]);
    p.same("mcur", &[0x19, 0x02, 0xFF]);
}

#[test]
fn routines_and_dtc_setting_match() {
    let mut p = Pair::new("", |_| {});
    for ecu in ["bms", "vcu"] {
        for q in [&[0x31u8, 1, 0x02, 0x03][..], &[0x31, 3, 0x02, 0x03], &[0x31, 2, 0x02, 0x03], &[0x31, 1, 0xFF, 0x00], &[0x31, 1], &[0x85, 0x02]] {
            p.same(ecu, q);
        }
        p.same(ecu, &[0x10, 0x03]);
        for q in [&[0x31u8, 1, 0x02, 0x03][..], &[0x31, 3, 0x02, 0x03], &[0x31, 1, 0xFF, 0x00], &[0x85, 0x02]] {
            p.same(ecu, q);
        }
        p.same(ecu, &[0x10, 0x02]);
        p.same(ecu, &[0x31, 1, 0xFF, 0x00]); // programming session but locked
    }
}

#[test]
fn rear_ecus_stop_answering_when_the_rear_link_is_down() {
    let mut p = Pair::new("F.linkR=true;", |s| s.command(Command::Fault { key: "link_r".into(), on: true }).unwrap());
    for ecu in ecus() {
        let r = p.same(ecu, &[0x22, 0xF1, 0x90]);
        let rear = ["zcr", "mcur", "bms", "obc"].contains(&ecu);
        assert_eq!(r.is_none(), rear, "{ecu}");
    }
}

#[test]
fn brute_force_raises_the_same_ids_event() {
    let mut p = Pair::new("", |_| {});
    p.same("gw", &[0x10, 0x03]);
    for _ in 0..3 {
        let (sj, sr) = p.seeds("gw");
        p.send_key("gw", sj, sr, false);
    }
    let ids: Vec<String> = serde_json::from_str(&js_eval(&mut p.js, "__ids()")).unwrap();
    let want = ids.iter().find(|m| m.starts_with("Repeated invalid SecurityAccess")).expect("js raises the event");
    assert!(p.sim.twin.events.iter().any(|e| &e.msg == want), "rust must raise '{want}', has {:?}", p.sim.twin.events);
}

#[test]
fn lockout_boundary_is_exact() {
    for (ticks_after, allowed) in [(499u64, false), (500, true)] {
        let mut p = Pair::new("", |_| {});
        p.same("gw", &[0x10, 0x03]);
        for _ in 0..3 {
            let (sj, sr) = p.seeds("gw");
            p.send_key("gw", sj, sr, false);
        }
        js_eval(&mut p.js, &format!("__stepN('cycle', {ticks_after}, {DT}, ''); 0"));
        p.sim.run_ticks(ticks_after);
        let (sj, sr) = p.seeds("gw");
        assert_eq!(sj.is_some() && sr.is_some(), allowed, "{ticks_after} ticks after the lockout");
    }
}
