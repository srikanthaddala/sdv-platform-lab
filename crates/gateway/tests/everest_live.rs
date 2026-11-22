//! Closed loop against a real EVerest charger (software-in-the-loop) over MQTT.
//! Needs the compose stack: `docker compose -f compose/everest/docker-compose.yml up -d`
//! then `cargo test -p gateway --test everest_live -- --ignored --nocapture`.
use gateway::everest::{self, Config};
use gateway::hub::Hub;
use rumqttc::{AsyncClient, Event, MqttOptions, Packet, QoS};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use twin_sim::Command;

#[derive(Default)]
struct Meter {
    kw: Vec<(Instant, f64)>,
    states: Vec<String>,
}

async fn wait_until(what: &str, secs: u64, mut f: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < end {
        if f() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    panic!("timed out after {secs} s waiting for: {what}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs the EVerest compose stack"]
async fn a_real_everest_session_derates_when_the_twins_pack_overheats() {
    let addr = std::env::var("SDV_EVEREST_MQTT").unwrap_or_else(|_| "127.0.0.1:11883".into());
    let (host, port) = addr.rsplit_once(':').map(|(h, p)| (h.to_string(), p.parse::<u16>().unwrap())).unwrap();

    // An independent observer of what the charger measures: a second MQTT client.
    let meter = Arc::new(Mutex::new(Meter::default()));
    let mut o = MqttOptions::new("test-observer", host.clone(), port);
    o.set_keep_alive(Duration::from_secs(5));
    let (obs, mut ev) = AsyncClient::new(o, 64);
    obs.subscribe("everest_external/nodered/1/powermeter/totalKw", QoS::AtMostOnce).await.unwrap();
    obs.subscribe("everest_external/nodered/1/state/state_string", QoS::AtMostOnce).await.unwrap();
    let m2 = meter.clone();
    tokio::spawn(async move {
        loop {
            match ev.poll().await {
                Ok(Event::Incoming(Packet::Publish(p))) => {
                    let t = String::from_utf8_lossy(&p.payload).trim().to_string();
                    let mut m = m2.lock().unwrap();
                    if p.topic.ends_with("totalKw") {
                        if let Ok(v) = t.parse() {
                            m.kw.push((Instant::now(), v));
                        }
                    } else {
                        m.states.push(t);
                    }
                }
                Ok(_) => {}
                Err(_) => tokio::time::sleep(Duration::from_millis(500)).await,
            }
        }
    });

    // Make sure no earlier session is running.
    obs.publish("everest_external/nodered/1/carsim/cmd/modify_charging_session", QoS::AtLeastOnce, false, "unplug").await.unwrap();
    tokio::time::sleep(Duration::from_secs(4)).await;
    meter.lock().unwrap().kw.clear();

    // The twin: weak cooling so the cell fault heats the pack within seconds of wall time at 20x.
    let hub = Hub::new(1, 20.0);
    hub.command(Command::SetSoc { soc: 0.3 }).unwrap();
    hub.command(Command::Param { name: "TMS_PUMP_DUTY".into(), value: 10.0 }).unwrap();
    tokio::spawn({ let h = hub.clone(); async move { h.run().await } });
    tokio::spawn(everest::run_everest(hub.clone(), host, port, Config { phases: 1, hysteresis_a: 0.5, min_current_a: 6.0 }, "1".into(), true));

    // The charger starts delivering to the twin: the 32 A offer on one phase is 7.36 kW, below what the twin could take.
    wait_until("charger delivering more than 5 kW", 40, || meter.lock().unwrap().kw.last().is_some_and(|(_, k)| *k > 5.0)).await;
    let baseline = meter.lock().unwrap().kw.iter().map(|(_, k)| *k).fold(0.0, f64::max);
    println!("baseline charging power at the charger: {baseline:.2} kW");
    assert!((6.5..=7.6).contains(&baseline), "expected about 7.36 kW (32 A x 230 V), got {baseline}");
    {
        let g = hub.lock();
        assert_eq!(g.sim.twin.mode, twin_core::Mode::Charge);
        assert_eq!(g.sim.twin.s.limiter.as_str(), "EVSE_OFFER", "the charger's offer is what limits a healthy twin");
    }

    // Heat the battery.
    hub.command(Command::Fault { key: "cell_hot".into(), on: true }).unwrap();
    let t_fault = Instant::now();
    wait_until("charger power below 40 % of baseline", 90, || meter.lock().unwrap().kw.last().is_some_and(|(_, k)| *k < baseline * 0.4)).await;
    println!("derated to {:.2} kW after {:.1} s wall ({:.0} s of vehicle time)", meter.lock().unwrap().kw.last().unwrap().1, t_fault.elapsed().as_secs_f64(), t_fault.elapsed().as_secs_f64() * 20.0);
    {
        let g = hub.lock();
        assert_eq!(g.sim.twin.s.limiter.as_str(), "BMS_T_DERATE");
        assert!(g.sim.twin.s.t_cell > 45.0, "{}", g.sim.twin.s.t_cell);
    }
    // A gradual derate, not a step: some measurement sits between the baseline and the derated value.
    let mid = meter.lock().unwrap().kw.iter().any(|(t, k)| *t > t_fault && *k < baseline * 0.9 && *k > baseline * 0.45);
    assert!(mid, "the session must derate gradually");

    // Eventually the pack is too hot to charge at all.
    wait_until("charging stops", 120, || meter.lock().unwrap().kw.last().is_some_and(|(_, k)| *k < 0.3)).await;
    let g = hub.lock();
    assert!(g.sim.twin.dtcs.iter().any(|d| d.code == "P0A7E" && d.active), "overtemperature DTC");
    let snap_ev = serde_json::to_value(&g.sim.twin.s.limiter).unwrap();
    let states = meter.lock().unwrap().states.clone();
    println!("final limiter {snap_ev}, states seen: {states:?}");
    assert!(states.iter().any(|s| s == "Car Paused"), "the charger must see the car pause the session: {states:?}");
}
