//! The fidelity contract (docs/PHASE2_PLAN.md section 4), as executable checks.
use twin_core::{Faults, Key, Mode, Twin};

const DT: f64 = 0.02;

fn run(tw: &mut Twin, secs: f64) {
    for _ in 0..(secs / DT).round() as usize {
        tw.step(DT);
    }
}

// 1. Determinism: same seed and inputs give bit-identical traces.
#[test]
fn same_seed_same_trace_bit_for_bit() {
    let trace = |seed| {
        let mut tw = Twin::new(seed);
        tw.f.cell_hot = true;
        let mut hashes = Vec::new();
        for i in 0..(600.0 / DT) as usize {
            tw.step(DT);
            if i % 25 == 0 {
                hashes.push(tw.state_hash());
            }
        }
        hashes
    };
    assert_eq!(trace(42), trace(42));
    assert_ne!(trace(42), trace(43), "the seed must actually matter (HPC load noise)");
}

#[test]
fn a_snapshot_resumes_to_the_identical_future() {
    let mut a = Twin::new(5);
    run(&mut a, 120.0);
    let json = serde_json::to_string(&a).unwrap();
    let mut b: Twin = serde_json::from_str(&json).unwrap();
    run(&mut a, 120.0);
    run(&mut b, 120.0);
    assert_eq!(a.state_hash(), b.state_hash());
}

// 2. Conservation within 1 % over any scenario.
fn assert_conserves(name: &str, tw: &Twin, ke0: f64) {
    let l = &tw.ledger;
    // Mechanical: work in = change in kinetic energy + work out.
    let lhs = l.e_trac - l.e_regen_mech - l.e_fric - l.e_resist;
    let dke = tw.kinetic_energy() - ke0;
    let scale = l.e_trac.max(l.e_regen_mech).max(1.0);
    let mech = (lhs - dke).abs() / scale;
    assert!(mech < 0.01, "{name}: mechanical balance off by {:.3} % ({lhs} vs dKE {dke})", mech * 100.0);
    // Electrical: battery energy = shaft energy + inverter loss + aux - recovered regen - charger input.
    let rhs = l.e_mech_elec + l.e_inv_loss + l.e_aux - l.e_regen_elec - l.e_chg;
    let escale = l.e_batt.abs().max(l.e_aux).max(1.0);
    let elec = (l.e_batt - rhs).abs() / escale;
    assert!(elec < 0.01, "{name}: electrical balance off by {:.3} % ({} vs {rhs})", elec * 100.0, l.e_batt);
    // The regen power reported on the bus matches the mechanical power taken at the wheels.
    if l.e_regen_mech > 1e3 {
        let bus = (l.e_regen_bus - l.e_regen_mech).abs() / l.e_regen_mech;
        assert!(bus < 0.01, "{name}: regen on bus differs from wheels by {:.3} %", bus * 100.0);
    }
}

#[test]
fn energy_is_conserved_over_two_drive_cycles() {
    let mut tw = Twin::new(1);
    run(&mut tw, 344.0);
    assert!(tw.ledger.e_trac > 1e6 && tw.ledger.e_regen_mech > 1e5, "cycle must drive and regenerate");
    assert_conserves("cycle", &tw, 0.0);
}

#[test]
fn energy_is_conserved_in_launch_and_braking() {
    let mut tw = Twin::new(1);
    tw.set_mode(Mode::Launch);
    run(&mut tw, 120.0);
    assert_conserves("launch", &tw, 0.0);
}

#[test]
fn energy_is_conserved_while_charging() {
    let mut tw = Twin::new(1);
    tw.s.soc = 0.4;
    tw.set_mode(Mode::Charge);
    run(&mut tw, 1800.0);
    assert!(tw.ledger.e_chg > 1e6);
    assert_conserves("charge", &tw, 0.0);
}

#[test]
fn battery_energy_matches_coulomb_counted_soc() {
    // Pack energy out of the battery, from the SOC change at the open-circuit voltage, equals the ledger.
    let mut tw = Twin::new(1);
    let soc0 = tw.s.soc;
    run(&mut tw, 344.0);
    let ah = (soc0 - tw.s.soc) * twin_core::spec::PACK_CAPACITY_AH;
    let ocv_mid = twin_core::spec::PACK_SERIES_CELLS
        * (twin_core::spec::CELL_OCV_BASE_V + twin_core::spec::CELL_OCV_SPAN_V * (soc0 + tw.s.soc) / 2.0);
    let from_soc = ah * 3600.0 * ocv_mid;
    let rel = (from_soc - tw.ledger.e_batt).abs() / tw.ledger.e_batt.abs();
    assert!(rel < 0.01, "SOC-derived energy {from_soc} vs ledger {} ({:.3} %)", tw.ledger.e_batt, rel * 100.0);
}

// 5. Every injected fault has a physical effect, and the matching DTC.
fn manual_full_throttle() -> Twin {
    let mut tw = Twin::new(1);
    tw.set_mode(Mode::Manual);
    tw.user.thr = 0.8;
    tw
}

#[test]
fn every_fault_changes_the_physics_and_sets_its_dtc() {
    type Check = fn(&Twin, &Twin) -> bool;
    let cases: [(&str, fn(&mut Twin), &str, Check); 4] = [
        ("cell_hot", |t| {
            t.f.cell_hot = true;
            t.p.set(Key::TMS_PUMP_DUTY, 10.0);
        }, "P0A7E", |h, f| f.s.t_cell > h.s.t_cell + 15.0),
        ("inv_oc", |t| t.f.inv_oc = true, "P0A3C", |h, f| f.s.t_r < 1.0 && h.s.t_r > 50.0),
        ("wss", |t| t.f.wss = true, "C0031", |h, f| f.ledger.e_regen_mech == 0.0 && h.ledger.e_regen_mech > 0.0),
        ("link_r", |t| t.f.link_r = true, "U0298", |h, f| f.s.t_r < 1.0 && h.s.t_r > 50.0),
    ];
    for (name, apply, dtc, effect) in cases {
        let (mut healthy, mut faulty) = (Twin::new(1), Twin::new(1));
        apply(&mut faulty);
        // Drive cycle with hard braking so regen exists on the healthy side.
        for tw in [&mut healthy, &mut faulty] {
            run(tw, 700.0);
        }
        // Rear torque only exists while accelerating, so compare mid-acceleration snapshots for torque faults.
        let (mut h2, mut f2) = (manual_full_throttle(), manual_full_throttle());
        apply(&mut f2);
        run(&mut h2, 5.0);
        run(&mut f2, 5.0);
        let physical = effect(&healthy, &faulty) || effect(&h2, &f2);
        assert!(physical, "{name}: fault has no measurable physical effect");
        assert!(faulty.dtcs.iter().any(|d| d.code == dtc && d.active), "{name}: DTC {dtc} not set; got {:?}",
            faulty.dtcs.iter().map(|d| &d.code).collect::<Vec<_>>());
        assert!(!healthy.dtcs.iter().any(|d| d.code == dtc), "{name}: healthy twin must not set {dtc}");
    }
}

#[test]
fn a_cleared_fault_leaves_a_stored_dtc_not_an_active_one() {
    let mut tw = Twin::new(1);
    tw.f = Faults { wss: true, ..Faults::default() };
    run(&mut tw, 5.0);
    assert_eq!(tw.dtcs[0].status, 0x09);
    tw.f.wss = false;
    run(&mut tw, 1.0);
    assert!(!tw.dtcs[0].active);
    assert_eq!(tw.dtcs[0].status, 0x08);
    tw.clear_inactive_dtcs("esc");
    assert!(tw.dtcs.is_empty());
}

// ---- charging behaviour added in Phase 2 (deliberate deviations from Phase 1, inactive at defaults) ----

fn charging_at(soc: f64, t_cell: f64, offer: Option<f64>) -> Twin {
    let mut tw = Twin::new(1);
    tw.set_mode(Mode::Charge);
    tw.s.soc = soc;
    tw.s.soc_shown = soc;
    tw.s.t_cell = t_cell;
    tw.s.offer_kw = offer;
    tw.step(0.02);
    tw
}

#[test]
fn a_hot_pack_accepts_less_charge_and_none_when_very_hot() {
    let cool = charging_at(0.5, 25.0, None);
    let warm = charging_at(0.5, 50.0, None); // 5 K over BMS_T_DERATE: half
    let hot = charging_at(0.5, 56.0, None);
    assert!((cool.s.p_chg - 11.0).abs() < 1e-9, "11 kW AC charger, got {}", cool.s.p_chg);
    assert!((warm.s.p_chg - cool.s.p_chg * 0.5).abs() < 1e-6, "{} vs {}", warm.s.p_chg, cool.s.p_chg);
    assert_eq!(hot.s.p_chg, 0.0);
    assert_eq!(cool.s.limiter.as_str(), "OBC_P_MAX");
    assert_eq!(warm.s.limiter.as_str(), "BMS_T_DERATE");
}

#[test]
fn the_charger_offer_caps_power_and_is_reported_as_the_limiter() {
    let free = charging_at(0.5, 25.0, None);
    let capped = charging_at(0.5, 25.0, Some(3.0));
    let loose = charging_at(0.5, 25.0, Some(50.0));
    let off = charging_at(0.5, 25.0, Some(0.0));
    let negative = charging_at(0.5, 25.0, Some(-5.0));
    assert_eq!(capped.s.p_chg, 3.0);
    assert_eq!(capped.s.limiter.as_str(), "EVSE_OFFER");
    assert_eq!(loose.s.p_chg, free.s.p_chg, "an offer above what the vehicle takes changes nothing");
    assert_eq!(loose.s.limiter.as_str(), "OBC_P_MAX");
    assert_eq!(off.s.p_chg, 0.0);
    assert_eq!(negative.s.p_chg, 0.0, "a nonsense offer cannot push energy out of the pack");
    // heat still wins when it is the tighter limit
    let both = charging_at(0.5, 50.0, Some(9.0));
    assert!((both.s.p_chg - 5.5).abs() < 1e-6 && both.s.limiter.as_str() == "BMS_T_DERATE");
}

#[test]
fn heating_the_pack_during_a_charge_session_derates_it_over_time() {
    let mut tw = Twin::new(1);
    tw.set_mode(Mode::Charge);
    tw.s.soc = 0.3;
    tw.p.set(Key::TMS_PUMP_DUTY, 10.0);
    run(&mut tw, 120.0);
    let before = tw.s.p_chg;
    assert!((before - 11.0).abs() < 0.01, "undisturbed charge runs at the charger limit: {before}");
    tw.f.cell_hot = true;
    let mut derated_at = None;
    for i in 0..(1800.0 / DT) as usize {
        tw.step(DT);
        if derated_at.is_none() && tw.s.p_chg < before - 0.5 {
            derated_at = Some(i as f64 * DT);
        }
    }
    assert!(derated_at.is_some(), "charging must derate under the cell fault");
    assert_eq!(tw.s.p_chg, 0.0, "and stop altogether when the pack is too hot: {} kW at {} C", tw.s.p_chg, tw.s.t_cell);
    assert!(tw.dtcs.iter().any(|d| d.code == "P0A7E" && d.active));
}

#[test]
fn energy_is_conserved_while_charging_against_a_varying_offer() {
    let mut tw = Twin::new(1);
    tw.set_mode(Mode::Charge);
    tw.s.soc = 0.4;
    for k in 0..40 {
        tw.s.offer_kw = Some(if k % 2 == 0 { 2.0 } else { 9.0 });
        run(&mut tw, 30.0);
    }
    assert!(tw.ledger.e_chg > 1e6);
    assert_conserves("charge with offer", &tw, 0.0);
}

// ---- hardware-in-the-loop: an external BMS ECU commands the current limits ----

fn launch_peak_kw(mut tw: Twin, secs: f64) -> f64 {
    tw.set_mode(Mode::Launch);
    let mut peak = 0.0f64;
    for _ in 0..(secs / DT) as usize {
        tw.step(DT);
        peak = peak.max(tw.s.p);
    }
    peak
}

#[test]
fn an_external_bms_limit_replaces_the_built_in_one_and_can_be_released() {
    let builtin = launch_peak_kw(Twin::new(1), 20.0);
    let mut ext = Twin::new(1);
    ext.s.bms_ext = Some(twin_core::BmsExternal { i_dis_max_a: 150.0, i_chg_max_a: 250.0 });
    let limited = launch_peak_kw(ext.clone(), 20.0);
    assert!(builtin > 180.0 && limited < 70.0 && limited > 40.0, "{builtin} kW built-in vs {limited} kW with a 150 A external limit");
    assert_eq!(ext.s.limiter.as_str(), "—");
    let mut t = ext;
    t.set_mode(Mode::Launch);
    run(&mut t, 5.0);
    assert_eq!(t.s.limiter.as_str(), "BMS_I_DIS_MAX");
    t.s.bms_ext = None;
    run(&mut t, 5.0);
    assert!(t.s.p > 100.0, "built-in BMS limit applies again: {} kW", t.s.p);
}

#[test]
fn the_external_bms_owns_derating_and_the_charge_limit() {
    // Built-in: a 50 C pack halves charging. External firmware that does not derate gets what it asks for.
    let mut tw = charging_at(0.5, 50.0, None);
    let halved = tw.s.p_chg;
    tw = Twin::new(1);
    tw.set_mode(Mode::Charge);
    tw.s.soc = 0.5;
    tw.s.t_cell = 50.0;
    tw.s.bms_ext = Some(twin_core::BmsExternal { i_dis_max_a: 600.0, i_chg_max_a: 250.0 });
    tw.step(0.02);
    assert!(tw.s.p_chg > halved * 1.5, "{} vs {halved}", tw.s.p_chg);
    // a small external charge limit is respected
    tw.s.bms_ext = Some(twin_core::BmsExternal { i_dis_max_a: 600.0, i_chg_max_a: 10.0 });
    tw.step(0.02);
    assert!(tw.s.p_chg < 4.5, "{}", tw.s.p_chg);
    // zero limits (the fail-safe) mean no power either way
    tw.s.bms_ext = Some(twin_core::BmsExternal { i_dis_max_a: 0.0, i_chg_max_a: 0.0 });
    tw.step(0.02);
    assert_eq!(tw.s.p_chg, 0.0);
}
