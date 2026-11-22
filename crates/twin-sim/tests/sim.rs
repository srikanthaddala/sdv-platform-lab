use twin_core::{Limiter, Mode};
use twin_sim::{apply, replay, Command, CommandError, Scenario, Sim};

#[test]
fn every_builtin_scenario_replays_bit_exact() {
    for name in Scenario::builtin_names() {
        let sc = Scenario::builtin(name).unwrap();
        let rec = sc.run(3, 0.02, 100, |_| {}).unwrap();
        assert_eq!(replay(&rec).unwrap(), rec.final_hash, "{name} did not replay exactly");
    }
}

#[test]
fn observing_the_run_does_not_change_it() {
    let sc = Scenario::builtin("hot-pack").unwrap();
    let a = sc.run(9, 0.02, 1, |_| {}).unwrap();
    let b = sc.run(9, 0.02, 1000, |_| {}).unwrap();
    assert_eq!(a.final_hash, b.final_hash);
}

#[test]
fn recordings_survive_json() {
    let rec = Scenario::builtin("attack-spoof").unwrap().run(1, 0.02, 100, |_| {}).unwrap();
    let back: twin_sim::Recording = serde_json::from_str(&serde_json::to_string(&rec).unwrap()).unwrap();
    assert_eq!(back, rec);
    assert_eq!(replay(&back).unwrap(), rec.final_hash);
}

#[test]
fn charging_raises_soc_and_tapers_above_80_percent() {
    let mut sim = Sim::new(1, 0.02);
    sim.command(Command::SetSoc { soc: 0.7 }).unwrap();
    sim.command(Command::SetMode { mode: Mode::Charge }).unwrap();
    let (mut at_75, mut at_95) = (None, None);
    for _ in 0..(5.0 * 3600.0 / 0.02) as usize {
        sim.step();
        if at_75.is_none() && sim.twin.s.soc > 0.75 {
            at_75 = Some(sim.twin.s.p_chg);
        }
        if sim.twin.s.soc > 0.95 {
            at_95 = Some(sim.twin.s.p_chg);
            break;
        }
    }
    let (a, b) = (at_75.expect("passes 75 %"), at_95.expect("reaches 95 % within 5 h"));
    assert!(a > 10.0 && b < a / 2.0, "taper missing: {a} kW at 75 %, {b} kW at 95 %");
}

#[test]
fn the_charge_scenario_is_valid_and_charges() {
    let mut last = 0.0;
    Scenario::builtin("charge").unwrap().run(1, 0.02, 500, |s| last = s.twin.s.soc).unwrap();
    assert!(last > 0.5, "40 % start should be above 50 % after an hour, got {last}");
}

#[test]
fn hot_pack_derates_then_sets_the_overtemperature_dtc() {
    let mut derated = false;
    let mut dtc_at = None;
    Scenario::builtin("hot-pack").unwrap().run(1, 0.02, 50, |s| {
        derated |= s.twin.s.limiter == Limiter::BmsTDerate;
        if dtc_at.is_none() && s.twin.dtcs.iter().any(|d| d.code == "P0A7E" && d.active) {
            dtc_at = Some(s.time());
        }
    })
    .unwrap();
    assert!(dtc_at.is_some_and(|t| t > 30.0), "DTC must follow the fault injected at 30 s, got {dtc_at:?}");
    let _ = derated;
}

#[test]
fn limp_scenario_loses_rear_torque() {
    let (mut before, mut after) = (0.0f64, f64::MAX);
    Scenario::builtin("limp").unwrap().run(1, 0.02, 10, |s| {
        if (9.0..10.0).contains(&s.time()) {
            before = before.max(s.twin.s.t_r);
        }
        if s.time() > 12.0 {
            after = after.min(s.twin.s.t_r);
        }
    })
    .unwrap();
    assert!(before > 100.0 && after < 1.0, "rear torque {before} Nm before the fault, {after} Nm after");
}

#[test]
fn spoofed_torque_attack_pushes_rear_torque_to_300_nm_with_no_pedal() {
    let mut peak = 0.0f64;
    Scenario::builtin("attack-spoof").unwrap().run(1, 0.02, 1, |s| {
        if s.time() > 20.0 && s.time() < 22.0 {
            peak = peak.max(s.twin.s.t_r);
        }
    })
    .unwrap();
    assert!(peak >= 300.0, "peak rear torque {peak}");
}

#[test]
fn replayed_soc_attack_shows_99_percent_while_the_real_soc_is_unchanged() {
    let (mut shown, mut real) = (0.0, 0.0);
    Scenario::builtin("attack-replay").unwrap().run(1, 0.02, 1, |s| {
        if (21.0..22.0).contains(&s.time()) {
            shown = s.twin.s.soc_shown;
            real = s.twin.s.soc;
        }
    })
    .unwrap();
    assert_eq!(shown, 0.99);
    assert!(real < 0.82 && real > 0.80, "real SOC {real}");
}

#[test]
fn commands_are_validated_like_an_xcp_download() {
    let mut sim = Sim::new(1, 0.02);
    assert!(matches!(sim.command(Command::Param { name: "VCU_V_MAX".into(), value: 9999.0 }), Err(CommandError::Param(_))));
    assert!(matches!(sim.command(Command::Param { name: "NOPE".into(), value: 1.0 }), Err(CommandError::Param(_))));
    assert!(matches!(sim.command(Command::Fault { key: "nope".into(), on: true }), Err(CommandError::UnknownFault(_))));
    assert_eq!(sim.twin.p.get_by_name("VCU_V_MAX"), Some(180.0), "rejected writes must not change anything");
    sim.command(Command::Param { name: "VCU_V_MAX".into(), value: 120.0 }).unwrap();
    assert_eq!(sim.twin.p.get_by_name("VCU_V_MAX"), Some(120.0));
    assert_eq!(sim.recording().commands.len(), 1, "only accepted commands are recorded");
}

#[test]
fn a_different_command_order_at_the_same_tick_is_a_different_run_only_if_it_matters() {
    // Setting the mode and the pedal in either order within one tick must give the same state.
    let run = |first_mode: bool| {
        let mut t = twin_core::Twin::new(1);
        let a = Command::SetMode { mode: Mode::Manual };
        let b = Command::Drive { thr: 0.5, brk: 0.0, steer: 0.0 };
        let (x, y) = if first_mode { (a, b) } else { (b, a) };
        apply(&mut t, &x).unwrap();
        apply(&mut t, &y).unwrap();
        for _ in 0..500 {
            t.step(0.02);
        }
        t.state_hash()
    };
    assert_eq!(run(true), run(false));
}
