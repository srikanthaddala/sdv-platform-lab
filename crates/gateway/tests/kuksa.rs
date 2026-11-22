//! Integration against the real Eclipse KUKSA databroker (needs Docker): `cargo test -p gateway --test kuksa -- --ignored`.
use gateway::hub::Hub;
use gateway::kuksa::{self, pb::kuksa::val::v2::value::TypedValue};
use serde_json::json;
use std::process::Command;
use std::time::Duration;

const IMAGE: &str = "ghcr.io/eclipse-kuksa/kuksa-databroker:0.7.2";

struct Broker(String);
impl Drop for Broker {
    fn drop(&mut self) {
        let _ = Command::new("docker").args(["rm", "-f", &self.0]).output();
    }
}

fn start_databroker() -> (Broker, String) {
    let vss = concat!(env!("CARGO_MANIFEST_DIR"), "/../../generated/vss.json");
    assert!(std::path::Path::new(vss).exists(), "run `cargo run -p xtask -- gen` first");
    let name = format!("sdv-kuksa-test-{}", std::process::id());
    let out = Command::new("docker")
        .args(["run", "-d", "--rm", "--name", &name, "-p", "127.0.0.1::55555", "-v", &format!("{vss}:/vss.json:ro"), IMAGE, "--vss", "/vss.json", "--insecure"])
        .output()
        .expect("docker is installed");
    assert!(out.status.success(), "docker run failed: {}", String::from_utf8_lossy(&out.stderr));
    let b = Broker(name.clone());
    let port = Command::new("docker").args(["port", &name, "55555/tcp"]).output().unwrap();
    let port = String::from_utf8_lossy(&port.stdout).lines().next().unwrap().rsplit(':').next().unwrap().trim().to_string();
    (b, format!("http://127.0.0.1:{port}"))
}

fn float(v: Option<kuksa::pb::kuksa::val::v2::Value>) -> f64 {
    match v.and_then(|v| v.typed_value) {
        Some(TypedValue::Float(f)) => f as f64,
        other => panic!("expected float, got {other:?}"),
    }
}

#[tokio::test]
#[ignore = "needs docker"]
async fn the_live_twin_is_visible_to_a_vss_client_through_the_databroker() {
    let (_broker, ep) = start_databroker();
    // wait for the databroker
    let mut ready = false;
    for _ in 0..40 {
        if kuksa::get_value(&ep, "Vehicle.Speed").await.is_ok() {
            ready = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    assert!(ready, "databroker did not come up");

    let hub = Hub::new(1, 20.0);
    tokio::spawn({ let h = hub.clone(); async move { h.run().await } });
    tokio::spawn(kuksa::run_kuksa(hub.clone(), ep.clone(), 10.0));
    tokio::time::sleep(Duration::from_millis(1500)).await;

    let want = hub.signals_json();
    let speed = float(kuksa::get_value(&ep, "Vehicle.Speed").await.unwrap());
    assert!(speed >= 0.0 && speed < 200.0);
    // every float signal the twin publishes is readable and in the right neighbourhood
    let mut checked = 0;
    for s in hub.spec.signals.iter().filter(|s| s.dtype == "float") {
        let got = float(kuksa::get_value(&ep, &s.path).await.unwrap_or_else(|e| panic!("{}: {e}", s.path)));
        let now = want[&s.path].as_f64().unwrap();
        assert!(got.is_finite(), "{}", s.path);
        // the vehicle keeps moving while we read, so only check slow quantities tightly
        if s.path.ends_with("StateOfCharge.Displayed") {
            assert!((got - now).abs() < 1.0, "{}: {got} vs {now}", s.path);
        }
        checked += 1;
    }
    assert!(checked >= 18, "{checked} float signals checked");
    let v = kuksa::get_value(&ep, "Vehicle.Private.VCU.ActiveLimiter").await.unwrap().unwrap();
    assert!(matches!(v.typed_value, Some(TypedValue::String(_))));

    // a mode change shows up as a boolean signal
    hub.command(twin_sim::Command::SetMode { mode: twin_core::Mode::Charge }).unwrap();
    tokio::time::sleep(Duration::from_millis(600)).await;
    let c = kuksa::get_value(&ep, "Vehicle.Powertrain.TractionBattery.Charging.IsCharging").await.unwrap().unwrap();
    assert_eq!(c.typed_value, Some(TypedValue::Bool(true)));
    let _ = json!({});
}
