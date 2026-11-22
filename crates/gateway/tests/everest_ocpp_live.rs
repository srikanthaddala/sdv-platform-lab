//! ISO 15118-2 AC session against EVerest with an OCPP 2.0.1 CSMS (MaEVe), with the twin as the car.
//! Needs the stack from compose/ocpp (run ./setup.sh), then in that stack's charger container ISO TLS must be off
//! (the demo's contract certificate is expired, so Plug and Charge cannot authorise; see docs/STATUS.md):
//!   docker exec sdv-ocpp-everest-1 sed -i 's/tls_active: true/tls_active: false/' /ext/source/config/config-sil-ocpp201-pnc.yaml
//! then restart the charger and run:
//!   cargo test -p gateway --test everest_ocpp_live -- --ignored --nocapture
use gateway::everest::{self, Config};
use gateway::hub::Hub;
use rumqttc::{AsyncClient, Event, MqttOptions, Packet, QoS};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use twin_sim::Command as Cmd;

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

fn csms_log() -> String {
    let compose = concat!(env!("CARGO_MANIFEST_DIR"), "/../../compose/ocpp/docker-compose.yml");
    let out = Command::new("docker").args(["compose", "-f", compose, "logs", "--no-color", "manager"]).output().expect("docker");
    String::from_utf8_lossy(&out.stdout).to_string()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs the compose/ocpp stack"]
async fn an_iso15118_session_under_an_ocpp_csms_derates_when_the_twins_pack_overheats() {
    let addr = std::env::var("SDV_EVEREST_MQTT").unwrap_or_else(|_| "127.0.0.1:11883".into());
    let (host, port) = addr.rsplit_once(':').map(|(h, p)| (h.to_string(), p.parse::<u16>().unwrap())).unwrap();

    let kw: Arc<Mutex<Vec<(Instant, f64)>>> = Arc::default();
    let states: Arc<Mutex<Vec<String>>> = Arc::default();
    let mut o = MqttOptions::new("ocpp-observer", host.clone(), port);
    o.set_keep_alive(Duration::from_secs(5));
    let (obs, mut ev) = AsyncClient::new(o, 64);
    obs.subscribe("everest_external/nodered/1/powermeter/totalKw", QoS::AtMostOnce).await.unwrap();
    obs.subscribe("everest_external/nodered/1/state/state_string", QoS::AtMostOnce).await.unwrap();
    let (k2, s2) = (kw.clone(), states.clone());
    tokio::spawn(async move {
        loop {
            match ev.poll().await {
                Ok(Event::Incoming(Packet::Publish(p))) => {
                    let t = String::from_utf8_lossy(&p.payload).trim().to_string();
                    if p.topic.ends_with("totalKw") {
                        if let Ok(v) = t.parse() {
                            k2.lock().unwrap().push((Instant::now(), v));
                        }
                    } else {
                        s2.lock().unwrap().push(t);
                    }
                }
                Ok(_) => {}
                Err(_) => tokio::time::sleep(Duration::from_millis(500)).await,
            }
        }
    });
    obs.publish("everest_external/nodered/1/carsim/cmd/modify_charging_session", QoS::AtLeastOnce, false, "unplug").await.unwrap();
    tokio::time::sleep(Duration::from_secs(8)).await;
    kw.lock().unwrap().clear();
    states.lock().unwrap().clear();

    let hub = Hub::new(1, 20.0);
    hub.command(Cmd::SetSoc { soc: 0.3 }).unwrap();
    hub.command(Cmd::Param { name: "TMS_PUMP_DUTY".into(), value: 10.0 }).unwrap();
    tokio::spawn({ let h = hub.clone(); async move { h.run().await } });
    // SDV_PNC=1: Plug and Charge (stack started with PNC=1 ./setup.sh): the car pays with its contract certificate over
    // ISO TLS and no RFID token is presented. Otherwise external payment with the RFID token.
    let pnc = std::env::var("SDV_PNC").is_ok();
    // SDV_ISO20=1: ISO 15118-20 AC (stack started with ISO20=1 ./setup.sh). That EVerest configuration has no OCPP module.
    let iso20 = std::env::var("SDV_ISO20").is_ok();
    let cfg = Config { phases: 1, iso15118: true, auth_token: (!pnc).then(|| "DEADBEEF".into()), ..Config::default() };
    tokio::spawn(everest::run_everest(hub.clone(), host, port, cfg, "1".into(), true));

    // The ISO 15118 session is established (SLAC, V2G messages, authorisation by token over OCPP) and charging starts.
    wait_until("charging above 2.5 kW", 120, || kw.lock().unwrap().last().is_some_and(|(_, k)| *k > 2.5)).await;
    let baseline = kw.lock().unwrap().iter().map(|(_, k)| *k).fold(0.0, f64::max);
    println!("baseline at the charger: {baseline:.2} kW; states so far: {:?}", states.lock().unwrap());
    if iso20 {
        assert!((3.2..=7.6).contains(&baseline), "16 to 32 A on one phase: {baseline}");
    } else {
        assert!((3.2..=3.9).contains(&baseline), "the OCPP profile offers 16 A on one phase (3.68 kW): {baseline}");
    }
    if !iso20 {
        assert!(hub.lock().sim.twin.s.limiter.as_str() == "EVSE_OFFER");
    }

    hub.command(Cmd::Fault { key: "cell_hot".into(), on: true }).unwrap();
    let t0 = Instant::now();
    wait_until("charger power below 60 % of baseline", 120, || kw.lock().unwrap().last().is_some_and(|(_, k)| *k < baseline * 0.6)).await;
    println!("derating started {:.1} s after the fault", t0.elapsed().as_secs_f64());
    wait_until("car pauses the session", 180, || states.lock().unwrap().iter().any(|s| s == "Car Paused")).await;
    wait_until("charger reads zero", 30, || kw.lock().unwrap().last().is_some_and(|(_, k)| *k < 0.3)).await;
    assert!(hub.lock().sim.twin.dtcs.iter().any(|d| d.code == "P0A7E" && d.active));

    if iso20 {
        let out = Command::new("docker").args(["exec", "sdv-ocpp-everest-1", "cat", "/tmp/everest.log"]).output().unwrap();
        let ev = String::from_utf8_lossy(&out.stdout);
        assert!(ev.contains("AcChargeLoopReq"), "ISO 15118-20 AC charge loop messages");
        println!("ISO 15118-20: {} AcChargeLoop exchanges", ev.matches("AcChargeLoopReq").count());
        return;
    }
    // The OCPP backend saw the whole thing: it received transaction events from this charge station.
    let log = csms_log();
    assert!(log.contains("csId=cp001"), "the charge station is registered at the CSMS");
    assert!(log.contains("call.action=BootNotification"), "OCPP 2.0.1 boot");
    assert!(log.contains("call.action=Authorize"), "the RFID token was authorised over OCPP");
    assert!(log.contains("call.action=TransactionEvent"), "the CSMS received TransactionEvent messages for the session");
    println!("CSMS saw {} TransactionEvent log lines", log.matches("call.action=TransactionEvent").count());
    if pnc {
        let out = Command::new("docker").args(["exec", "sdv-ocpp-everest-1", "cat", "/tmp/everest.log"]).output().unwrap();
        let ev = String::from_utf8_lossy(&out.stdout);
        assert!(ev.contains("Incoming TLS connection"), "ISO 15118 ran over TLS");
        assert!(ev.contains("Local contract validation result: Valid"), "the contract certificate validated");
        assert!(!ev.contains("Local contract validation result: Expired"));
        println!("Plug and Charge: ISO TLS and a valid contract certificate");
    }
}
