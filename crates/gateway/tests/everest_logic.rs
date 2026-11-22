use gateway::everest::*;
use twin_core::{Mode, Twin};

fn view(state: &str, a: Option<f64>) -> EvseView {
    EvseView { state: state.into(), max_current_a: a, power_kw: None, energy_kwh: None }
}

#[test]
fn charger_states_map_to_phases() {
    assert_eq!(phase("Charging"), Phase::Charging);
    assert_eq!(phase("ChargingPausedEV"), Phase::Paused);
    assert_eq!(phase("Charging paused EVSE"), Phase::Paused);
    assert_eq!(phase("Unplugged"), Phase::Unplugged);
    assert_eq!(phase("Finished"), Phase::Finished);
    assert_eq!(phase("Error"), Phase::Faulted);
    assert_eq!(phase("AuthRequired"), Phase::Preparing);
    assert_eq!(phase("something new"), Phase::Preparing, "unknown states must not be mistaken for charging");
}

#[test]
fn the_offer_follows_the_pilot_current_and_phase_count() {
    let one = Config { phases: 1, ..Config::default() };
    let three = Config { phases: 3, ..Config::default() };
    assert!((offer_kw(&view("Charging", Some(16.0)), &one).unwrap() - 3.68).abs() < 1e-9);
    assert!((offer_kw(&view("Charging", Some(16.0)), &three).unwrap() - 11.04).abs() < 1e-9);
    assert_eq!(offer_kw(&view("Preparing", None), &one), None, "no offer known yet");
    assert_eq!(offer_kw(&view("Unplugged", Some(16.0)), &one), Some(0.0));
    assert_eq!(offer_kw(&view("Finished", Some(16.0)), &one), Some(0.0));
    assert_eq!(offer_kw(&view("Error", Some(16.0)), &one), Some(0.0));
    assert_eq!(offer_kw(&view("Charging", Some(-3.0)), &one), Some(0.0), "negative current is nonsense");
}

#[test]
fn the_ev_never_draws_more_than_the_charger_offers() {
    let c = Config::default();
    assert_eq!(ev_current_a(11.0, &view("Charging", Some(16.0)), &c), 16.0);
    assert_eq!(ev_current_a(2.3, &view("Charging", Some(16.0)), &c), 10.0);
    assert_eq!(ev_current_a(0.0, &view("Charging", Some(16.0)), &c), 0.0);
    assert_eq!(ev_current_a(-4.0, &view("Charging", Some(16.0)), &c), 0.0);
    assert_eq!(ev_current_a(5.0, &view("Charging", None), &c), 21.7);
}

#[test]
fn scripts_use_the_evse_car_simulator_syntax() {
    assert_eq!(start_script(16.0, 3), "sleep 1;iec_wait_pwr_ready;sleep 1;draw_power_regulated 16.0,3;sleep 36000#unplug");
    assert_eq!(modify_script(12.34, 1), "draw_power_regulated 12.3,1;sleep 36000");
    assert_eq!(topics::execute("1"), "everest_external/nodered/1/carsim/cmd/execute_charging_session");
    assert_eq!(topics::modify("1"), "everest_external/nodered/1/carsim/cmd/modify_charging_session");
}

#[test]
fn the_governor_pauses_below_the_minimum_current_and_resumes_above_it() {
    let c = Config::default(); // 6 A minimum, 0.5 A hysteresis
    let mut g = CurrentGovernor::default();
    assert_eq!(g.update(16.0, &c), Some(EvAction::Draw(16.0)));
    assert_eq!(g.update(16.2, &c), None, "0.2 A change is not worth a message");
    assert_eq!(g.update(15.7, &c), None, "0.3 A from the last value sent");
    assert_eq!(g.update(15.4, &c), Some(EvAction::Draw(15.4)), "0.6 A from the last value sent");
    assert_eq!(g.update(8.0, &c), Some(EvAction::Draw(8.0)));
    assert_eq!(g.update(5.9, &c), Some(EvAction::Pause), "below 6 A the car pauses; it never draws 0 A, which EVerest reads as no limit");
    assert!(g.paused());
    assert_eq!(g.update(0.0, &c), None, "already paused");
    assert_eq!(g.update(3.0, &c), None);
    assert_eq!(g.update(6.0, &c), Some(EvAction::Draw(6.0)), "resumes as soon as the minimum is allowed");
    assert!(!g.paused());
    assert_eq!(g.update(6.1, &c), None);
    g.reset();
    assert_eq!(g.update(3.0, &c), Some(EvAction::Pause), "a fresh governor starting below the minimum pauses");
}

#[test]
fn the_pause_script_matches_the_car_simulator() {
    assert_eq!(pause_script(), "pause;sleep 36000");
    assert_eq!(phase("Car Paused"), Phase::Paused);
    assert_eq!(phase("StoppingCharging"), Phase::Finished);
}

/// The loop the bridge runs, with the charger modelled as an ideal current source: a hot pack must pull the
/// current down, and a charger that offers less must cap the twin.
#[test]
fn closed_loop_with_an_ideal_charger_derates_when_the_pack_heats_up() {
    let cfg = Config { phases: 3, ..Config::default() };
    let mut tw = Twin::new(1);
    tw.set_mode(Mode::Charge);
    tw.s.soc = 0.3;
    tw.p.set(twin_core::Key::TMS_PUMP_DUTY, 10.0);
    let mut evse = view("Charging", Some(16.0));
    let mut gov = CurrentGovernor::default();
    let mut drawn_a = 0.0;
    let mut meter_kw: Vec<f64> = Vec::new();
    for sec in 0..2400 {
        if sec == 300 {
            tw.f.cell_hot = true; // heat the battery
        }
        // charger offer into the twin, twin's acceptance out to the charger, once per second
        tw.s.offer_kw = offer_kw(&evse, &cfg);
        tw.s.delivered_kw = evse.power_kw; // what the charger measured last second
        for _ in 0..50 {
            tw.step(0.02);
        }
        let want = ev_current_a(tw.s.p_chg_max, &evse, &cfg);
        match gov.update(want, &cfg) {
            Some(EvAction::Draw(a)) => drawn_a = a,
            Some(EvAction::Pause) => drawn_a = 0.0,
            None => {}
        }
        meter_kw.push(drawn_a * VOLTS * 3.0 / 1000.0);
        evse.power_kw = Some(*meter_kw.last().unwrap());
    }
    let before = meter_kw[250];
    let after = *meter_kw.last().unwrap();
    assert!((before - 11.04).abs() < 0.2, "charger-limited before the fault: {before} kW");
    assert_eq!(after, 0.0, "pack too hot to charge: the car pauses and the meter reads zero");
    assert!(meter_kw.iter().skip(300).any(|k| *k < before - 1.0 && *k > 2.0), "derates gradually before the pause");
    assert!(gov.paused());
    // and the twin stops taking energy while paused: SOC stops rising
    let soc_end = tw.s.soc;
    for _ in 0..(60.0 / 0.02) as usize {
        tw.s.delivered_kw = Some(0.0);
        tw.step(0.02);
    }
    assert!(tw.s.soc <= soc_end + 1e-12, "no energy flows in while paused (the auxiliaries still draw): {} -> {}", soc_end, tw.s.soc);
    assert!(tw.dtcs.iter().any(|d| d.code == "P0A7E"));
}

#[test]
fn a_charger_that_offers_less_than_the_vehicle_could_take_caps_the_twin() {
    let cfg = Config { phases: 1, ..Config::default() };
    let mut tw = Twin::new(1);
    tw.set_mode(Mode::Charge);
    tw.s.soc = 0.4;
    let evse = view("Charging", Some(16.0)); // 3.68 kW single phase
    tw.s.offer_kw = offer_kw(&evse, &cfg);
    for _ in 0..500 {
        tw.step(0.02);
    }
    assert!((tw.s.p_chg - 3.68).abs() < 1e-9);
    assert_eq!(tw.s.limiter.as_str(), "EVSE_OFFER");
    assert!((ev_current_a(tw.s.p_chg, &evse, &cfg) - 16.0).abs() < 0.05);
}

#[test]
fn iso15118_and_ocpp_messages_match_the_demo() {
    assert_eq!(
        start_script_iso(16.0, 1),
        "sleep 1;iso_wait_slac_matched;iso_start_v2g_session ac,-1,-1;iso_wait_pwr_ready;iso_draw_power_regulated 16.0,1;sleep 36000#iso_stop_charging;iso_wait_v2g_session_stopped;unplug"
    );
    assert_eq!(modify_script_iso(9.26, 1), "iso_draw_power_regulated 9.3,1;sleep 36000");
    let t: serde_json::Value = serde_json::from_str(&token_message("DEADBEEF", 1)).unwrap();
    assert_eq!(t["id_token"], serde_json::json!({"value": "DEADBEEF", "type": "ISO14443"}));
    assert_eq!(t["authorization_type"], "RFID");
    assert_eq!(t["connectors"], serde_json::json!([1]));
    assert_eq!(TOKEN_TOPIC, "everest_api/dummy_token_provider/cmd/provide");
    assert!(!Config::default().iso15118 && Config::default().auth_token.is_none());
}
