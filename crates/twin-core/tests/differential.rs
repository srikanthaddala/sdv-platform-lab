//! Fidelity check 3 (regression): the Rust twin must reproduce the Phase 1 JavaScript model.
//! The original JS (tests/reference/phase1_model.js, extracted verbatim) is executed inside the pure-Rust `boa`
//! engine and compared step by step against `twin-core`, so nothing here is a hand-copied number.
use boa_engine::{Context, Source};
use serde::Deserialize;
use twin_core::{impact, Key, Mode, Params, Twin};

const JS: &str = include_str!("../../../tests/reference/phase1_model.js");

#[derive(Deserialize)]
#[allow(non_snake_case)]
struct Sample {
    t: f64, v: f64, soc: f64, Tcell: f64, TinvF: f64, TinvR: f64, Tcool: f64, I: f64, V: f64, P: f64,
    tF: f64, tR: f64, regen: f64, bar: f64, odo: f64, Pchg: f64, socShown: f64, limiter: String, dtc: String,
}

fn js() -> Context {
    let mut c = Context::default();
    c.eval(Source::from_bytes(JS)).expect("phase 1 model loads in boa");
    c
}
fn eval_str(c: &mut Context, code: &str) -> String {
    let v = c.eval(Source::from_bytes(code)).unwrap_or_else(|e| panic!("js error in `{code}`: {e}"));
    v.to_string(c).unwrap().to_std_string_escaped()
}
fn close(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-9 * 1.0_f64.max(a.abs()).max(b.abs())
}

struct Case {
    name: &'static str,
    mode: &'static str,
    seconds: f64,
    setup_js: &'static str,
    setup_rs: fn(&mut Twin),
}

fn mode_of(s: &str) -> Mode {
    match s {
        "cycle" => Mode::Cycle,
        "launch" => Mode::Launch,
        "manual" => Mode::Manual,
        _ => Mode::Charge,
    }
}

fn run_case(c: &Case) {
    let dt = 0.02;
    let every = 5;
    let mut ctx = js();
    let json = eval_str(&mut ctx, &format!("__run('{}', {}, {}, {}, {:?})", c.mode, c.seconds, dt, every, c.setup_js));
    let want: Vec<Sample> = serde_json::from_str(&json).unwrap();

    let mut tw = Twin::new(1);
    tw.set_mode(mode_of(c.mode));
    (c.setup_rs)(&mut tw);
    let n = (c.seconds / dt).round() as usize;
    let mut k = 0;
    for i in 1..=n {
        tw.step(dt);
        if i % every == 0 {
            let w = &want[k];
            k += 1;
            let s = &tw.s;
            let dtc = tw.dtcs.iter().map(|d| format!("{}:{}", d.code, d.status)).collect::<Vec<_>>().join(",");
            let fields = [
                ("t", s.t, w.t), ("v", s.v, w.v), ("soc", s.soc, w.soc), ("Tcell", s.t_cell, w.Tcell),
                ("TinvF", s.t_inv_f, w.TinvF), ("TinvR", s.t_inv_r, w.TinvR), ("Tcool", s.t_cool, w.Tcool),
                ("I", s.i, w.I), ("V", s.v_pack, w.V), ("P", s.p, w.P), ("tF", s.t_f, w.tF), ("tR", s.t_r, w.tR),
                ("regen", s.regen, w.regen), ("bar", s.bar, w.bar), ("odo", s.odo, w.odo), ("Pchg", s.p_chg, w.Pchg),
                ("socShown", s.soc_shown, w.socShown),
            ];
            for (name, a, b) in fields {
                assert!(close(a, b), "{}: step {i} t={:.2}s field {name}: rust {a} vs js {b}", c.name, s.t);
            }
            assert_eq!(s.limiter.as_str(), w.limiter, "{}: step {i} limiter", c.name);
            assert_eq!(dtc, w.dtc, "{}: step {i} dtc list", c.name);
        }
    }
    assert_eq!(k, want.len(), "{}: sample count", c.name);
}

#[test]
fn drive_cycle_matches_js() {
    run_case(&Case { name: "cycle", mode: "cycle", seconds: 400.0, setup_js: "", setup_rs: |_| {} });
}

#[test]
fn launch_matches_js() {
    run_case(&Case { name: "launch", mode: "launch", seconds: 120.0, setup_js: "", setup_rs: |_| {} });
}

#[test]
fn ac_charging_matches_js() {
    run_case(&Case {
        name: "charge",
        mode: "charge",
        seconds: 900.0,
        setup_js: "S.soc=0.5; S.socShown=0.5;",
        setup_rs: |t| {
            t.s.soc = 0.5;
            t.s.soc_shown = 0.5;
        },
    });
}

#[test]
fn charging_taper_above_80_percent_matches_js() {
    run_case(&Case {
        name: "charge-taper",
        mode: "charge",
        seconds: 600.0,
        setup_js: "S.soc=0.85; S.socShown=0.85;",
        setup_rs: |t| {
            t.s.soc = 0.85;
            t.s.soc_shown = 0.85;
        },
    });
}

#[test]
fn cell_overtemperature_fault_matches_js() {
    run_case(&Case {
        name: "cell_hot",
        mode: "cycle",
        seconds: 900.0,
        setup_js: "F.cellHot=true;",
        setup_rs: |t| t.f.cell_hot = true,
    });
}

#[test]
fn inverter_overcurrent_and_wheel_speed_fault_match_js() {
    run_case(&Case {
        name: "invOC+wss",
        mode: "cycle",
        seconds: 300.0,
        setup_js: "F.invOC=true; F.wss=true;",
        setup_rs: |t| {
            t.f.inv_oc = true;
            t.f.wss = true;
        },
    });
}

#[test]
fn rear_link_loss_matches_js() {
    run_case(&Case {
        name: "linkR",
        mode: "cycle",
        seconds: 200.0,
        setup_js: "F.linkR=true;",
        setup_rs: |t| t.f.link_r = true,
    });
}

#[test]
fn manual_with_spoofed_torque_matches_js() {
    run_case(&Case {
        name: "spoof",
        mode: "manual",
        seconds: 60.0,
        setup_js: "U.thr=0.1; U.brk=0; U.steer=0.2; S.spoof=1.5;",
        setup_rs: |t| {
            t.user.thr = 0.1;
            t.user.steer = 0.2;
            t.inject_spoofed_torque();
        },
    });
}

#[test]
fn replayed_soc_matches_js() {
    run_case(&Case {
        name: "replay",
        mode: "cycle",
        seconds: 60.0,
        setup_js: "S.replay=4;",
        setup_rs: |t| t.inject_replayed_soc(),
    });
}

#[test]
fn recalibrated_parameters_match_js() {
    run_case(&Case {
        name: "calibration",
        mode: "launch",
        seconds: 90.0,
        setup_js: "P.BMS_I_DIS_MAX=200; P.MCUR_TQ_MAX=500; P.VCU_V_MAX=120; P.VCU_TQ_SPLIT_F=70; P.ESC_REGEN_MAX=60;",
        setup_rs: |t| {
            t.p.set(Key::BMS_I_DIS_MAX, 200.0);
            t.p.set(Key::MCUR_TQ_MAX, 500.0);
            t.p.set(Key::VCU_V_MAX, 120.0);
            t.p.set(Key::VCU_TQ_SPLIT_F, 70.0);
            t.p.set(Key::ESC_REGEN_MAX, 60.0);
        },
    });
}

#[test]
fn low_soc_cutoff_matches_js() {
    run_case(&Case {
        name: "soc_min",
        mode: "cycle",
        seconds: 120.0,
        setup_js: "S.soc=0.052; S.socShown=0.052;",
        setup_rs: |t| {
            t.s.soc = 0.052;
            t.s.soc_shown = 0.052;
        },
    });
}

#[test]
fn impact_matches_js_for_defaults_and_random_calibrations() {
    let mut ctx = js();
    let mut rng = twin_core::rng::Rng::new(7);
    let mut trials: Vec<Params> = vec![Params::default()];
    for _ in 0..40 {
        let mut p = Params::default();
        for d in twin_core::spec::PARAMS.iter() {
            let x = d.min + (d.max - d.min) * rng.next_f64();
            p.set(d.key, (x / d.step).round() * d.step);
        }
        trials.push(p);
    }
    for p in trials {
        let obj = p.iter().map(|(k, v)| format!("{k}:{v:?}")).collect::<Vec<_>>().join(",");
        let json = eval_str(&mut ctx, &format!("__impact({{{obj}}})"));
        let want: Vec<f64> = serde_json::from_str(&json).unwrap();
        let got = impact(&p, twin_core::spec::MASS_KG);
        for (g, w) in got.iter().zip(want) {
            assert!(close(g.value, w), "impact {} rust {} vs js {} for {{{obj}}}", g.name, g.value, w);
        }
    }
}

// ---- meta tests: prove the harness can fail, and that the scenarios reach the behaviour worth comparing ----

#[test]
#[should_panic(expected = "field")]
fn harness_detects_a_deliberate_divergence() {
    run_case(&Case {
        name: "mutation",
        mode: "launch",
        seconds: 30.0,
        setup_js: "",
        setup_rs: |t| t.p.set(Key::BMS_I_DIS_MAX, 599.0), // JS keeps 600
    });
}

#[test]
fn scenarios_reach_every_limiter_and_dtc_they_claim_to_cover() {
    use std::collections::BTreeSet;
    let mut limiters = BTreeSet::new();
    let mut dtcs = BTreeSet::new();
    let mut seen = |tw: &mut Twin, secs: f64| {
        for _ in 0..(secs / 0.02) as usize {
            tw.step(0.02);
            limiters.insert(tw.s.limiter.as_str());
            for d in &tw.dtcs {
                dtcs.insert(d.code.clone());
            }
        }
    };
    let mut a = Twin::new(1);
    seen(&mut a, 400.0);
    let mut b = Twin::new(1);
    b.set_mode(Mode::Launch);
    seen(&mut b, 120.0);
    let mut c = Twin::new(1);
    c.f.cell_hot = true;
    seen(&mut c, 900.0);
    let mut d = Twin::new(1);
    d.f.inv_oc = true;
    d.f.wss = true;
    seen(&mut d, 300.0);
    let mut e = Twin::new(1);
    e.f.link_r = true;
    seen(&mut e, 100.0);
    let mut f = Twin::new(1);
    f.set_mode(Mode::Charge);
    seen(&mut f, 60.0);
    let mut g = Twin::new(1);
    g.s.soc = 0.052;
    seen(&mut g, 120.0);
    let mut h = Twin::new(1);
    h.set_mode(Mode::Launch);
    h.s.t_cell = 48.0;
    seen(&mut h, 60.0);
    let mut i = Twin::new(1);
    i.set_mode(Mode::Manual);
    i.user.thr = 1.0;
    i.p.set(Key::VCU_V_MAX, 100.0);
    seen(&mut i, 90.0);
    let mut j = Twin::new(1);
    j.set_mode(Mode::Manual);
    j.user.thr = 1.0;
    j.f.inv_oc = true;
    seen(&mut j, 60.0);
    let mut w = Twin::new(1);
    w.f.cell_hot = true;
    w.p.set(Key::TMS_PUMP_DUTY, 10.0);
    seen(&mut w, 900.0);
    let mut k = Twin::new(1);
    k.set_mode(Mode::Manual);
    k.user.thr = 1.0;
    k.s.t_inv_r = 125.0;
    k.s.t_inv_f = 122.0;
    seen(&mut k, 60.0);
    for want in ["BMS_I_DIS_MAX", "BMS_T_DERATE", "VCU_V_MAX", "Regen braking", "Rear axle in limp mode",
        "Regen off (ESC fault)", "OBC_P_MAX", "BMS_SOC_MIN", "ESC_BLEND_V_MIN", "MCU_T_LIMIT (inverter temp)"] {
        assert!(limiters.contains(want), "no scenario reaches limiter {want}; saw {limiters:?}");
    }
    for want in ["P0A7E", "P0A3C", "C0031", "U0298"] {
        assert!(dtcs.contains(want), "no scenario sets DTC {want}; saw {dtcs:?}");
    }
}

// ---- scenarios added after the coverage test showed these limiter branches were not being compared ----

#[test]
fn hot_pack_launch_derates_like_js() {
    run_case(&Case {
        name: "hot_launch",
        mode: "launch",
        seconds: 60.0,
        setup_js: "S.Tcell=48;",
        setup_rs: |t| t.s.t_cell = 48.0,
    });
}

#[test]
fn speed_limit_in_manual_matches_js() {
    run_case(&Case {
        name: "vmax",
        mode: "manual",
        seconds: 90.0,
        setup_js: "U.thr=1; U.brk=0; U.steer=0; P.VCU_V_MAX=100;",
        setup_rs: |t| {
            t.user.thr = 1.0;
            t.p.set(Key::VCU_V_MAX, 100.0);
        },
    });
}

#[test]
fn rear_limp_mode_under_full_throttle_matches_js() {
    run_case(&Case {
        name: "limp",
        mode: "manual",
        seconds: 60.0,
        setup_js: "U.thr=1; U.brk=0; U.steer=0; F.invOC=true;",
        setup_rs: |t| {
            t.user.thr = 1.0;
            t.f.inv_oc = true;
        },
    });
}

#[test]
fn inverter_overtemperature_derate_matches_js() {
    run_case(&Case {
        name: "inv_hot",
        mode: "manual",
        seconds: 60.0,
        setup_js: "U.thr=1; U.brk=0; U.steer=0; S.TinvR=125; S.TinvF=122;",
        setup_rs: |t| {
            t.user.thr = 1.0;
            t.s.t_inv_r = 125.0;
            t.s.t_inv_f = 122.0;
        },
    });
}

#[test]
fn cell_fault_with_weak_cooling_sets_overtemp_dtc_like_js() {
    run_case(&Case {
        name: "cell_hot_weak_cooling",
        mode: "cycle",
        seconds: 900.0,
        setup_js: "F.cellHot=true; P.TMS_PUMP_DUTY=10;",
        setup_rs: |t| {
            t.f.cell_hot = true;
            t.p.set(Key::TMS_PUMP_DUTY, 10.0);
        },
    });
}
