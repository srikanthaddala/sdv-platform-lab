//! MQTT with mutual TLS against a real Mosquitto, and KUKSA over TLS against the real databroker (needs Docker):
//!   cargo test -p gateway --test tls_live -- --ignored --nocapture
use gateway::hub::Hub;
use gateway::kuksa::{self, pb::kuksa::val::v2::value::TypedValue};
use gateway::{net, tls};
use rumqttc::{AsyncClient, Event, MqttOptions, Packet, QoS, TlsConfiguration, Transport};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

struct Container(String);
impl Drop for Container {
    fn drop(&mut self) {
        let _ = Command::new("docker").args(["rm", "-f", &self.0]).output();
    }
}

fn run(name: &str, args: &[&str]) -> (Container, u16, u16) {
    let out = Command::new("docker").args(["run", "-d", "--rm", "--name", name]).args(args).output().expect("docker");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let c = Container(name.into());
    let port = |inner: &str| {
        let o = Command::new("docker").args(["port", name, inner]).output().unwrap();
        String::from_utf8_lossy(&o.stdout).lines().next().map(|l| l.rsplit(':').next().unwrap().trim().parse().unwrap()).unwrap_or(0)
    };
    let (a, b) = (port("8883/tcp"), port("55555/tcp"));
    (c, a, b)
}

fn pki_dir(tag: &str) -> (pki::Pki, PathBuf) {
    let p = pki::generate(&["gateway", "backend"]).unwrap();
    let dir = std::env::temp_dir().join(format!("sdv-tls-{tag}-{}", std::process::id()));
    p.write(&dir).unwrap();
    (p, dir)
}

fn mqtt_tls(p: &pki::Pki, client: Option<&str>) -> Transport {
    let c = client.map(|n| p.client(n));
    let cfg = tls::client_config(&p.ca.cert, c.map(|c| (c.cert.as_str(), c.key.as_str()))).unwrap();
    Transport::tls_with_config(TlsConfiguration::Rustls(cfg))
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs docker"]
async fn mqtt_with_mutual_tls_carries_telemetry_and_diagnostics_and_refuses_clients_without_a_certificate() {
    let (p, dir) = pki_dir("mqtt");
    let conf = dir.join("mosquitto.conf");
    std::fs::write(&conf, "listener 8883\ncafile /certs/ca.pem\ncertfile /certs/server.pem\nkeyfile /certs/server.key\nrequire_certificate true\nuse_identity_as_username true\nallow_anonymous false\n").unwrap();
    let name = format!("sdv-mqtt-tls-{}", std::process::id());
    let (_c, port, _) = run(&name, &["-p", "127.0.0.1::8883", "-v", &format!("{}:/certs:ro", dir.display()), "-v", &format!("{}:/mosquitto/config/mosquitto.conf:ro", conf.display()), "eclipse-mosquitto:2"]);
    tokio::time::sleep(Duration::from_secs(2)).await;

    let hub = Hub::new(1, 50.0);
    tokio::spawn({ let h = hub.clone(); async move { h.run().await } });
    let gw = p.client("gateway");
    let cfg = tls::client_config(&p.ca.cert, Some((&gw.cert, &gw.key))).unwrap();
    tokio::spawn(net::run_mqtt_tls(hub.clone(), "localhost".into(), port, Some(cfg)));

    // A backend with its own certificate sees telemetry and gets a diagnostic answer.
    let mut o = MqttOptions::new("backend", "localhost", port);
    o.set_transport(mqtt_tls(&p, Some("backend")));
    let (c, mut ev) = AsyncClient::new(o, 16);
    let vin = "XSDV0PLAT00000042";
    c.subscribe(format!("vehicle/{vin}/telemetry"), QoS::AtLeastOnce).await.unwrap();
    c.subscribe(format!("vehicle/{vin}/diag/resp"), QoS::AtLeastOnce).await.unwrap();
    let (mut tele, mut diag, mut asked) = (false, false, false);
    let end = tokio::time::Instant::now() + Duration::from_secs(15);
    while !(tele && diag) && tokio::time::Instant::now() < end {
        if let Ok(Ok(e)) = tokio::time::timeout(Duration::from_millis(500), ev.poll()).await {
            match e {
                Event::Incoming(Packet::SubAck(_)) if !asked => {
                    asked = true;
                    tokio::time::sleep(Duration::from_millis(500)).await;
                    c.publish(format!("vehicle/{vin}/diag/req"), QoS::AtLeastOnce, false, r#"{"id":"t","ecu":"bms","uds":"22 F1 90"}"#).await.unwrap();
                }
                Event::Incoming(Packet::Publish(m)) => {
                    if m.topic.ends_with("telemetry") { tele = true } else { diag = String::from_utf8_lossy(&m.payload).contains("62 F1 90") }
                }
                _ => {}
            }
        }
    }
    assert!(tele && diag, "telemetry {tele}, diagnostic answer {diag}");

    // A client without a certificate does not get in.
    let mut o = MqttOptions::new("intruder", "localhost", port);
    o.set_transport(mqtt_tls(&p, None));
    let (_c2, mut ev2) = AsyncClient::new(o, 4);
    let r = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match ev2.poll().await {
                Ok(Event::Incoming(Packet::ConnAck(_))) => return true,
                Err(_) => return false,
                _ => {}
            }
        }
    })
    .await
    .unwrap_or(false);
    assert!(!r, "a client without a certificate must not connect");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs docker"]
async fn kuksa_over_tls_carries_the_twins_signals_and_plain_connections_fail() {
    let (p, dir) = pki_dir("kuksa");
    let vss = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../generated/vss.json").canonicalize().expect("run xtask gen");
    let name = format!("sdv-kuksa-tls-{}", std::process::id());
    let (_c, _, port) = run(&name, &[
        "-p", "127.0.0.1::55555", "-v", &format!("{}:/certs:ro", dir.display()), "-v", &format!("{}:/vss.json:ro", vss.display()),
        "ghcr.io/eclipse-kuksa/kuksa-databroker:0.7.2", "--vss", "/vss.json", "--tls-cert", "/certs/server.pem", "--tls-private-key", "/certs/server.key",
    ]);
    let ep = format!("https://localhost:{port}");
    let mut ready = false;
    for _ in 0..40 {
        if kuksa::get_value_tls(&ep, "Vehicle.Speed", Some(&p.ca.cert)).await.is_ok() {
            ready = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    assert!(ready, "databroker with TLS did not come up");
    let hub = Hub::new(1, 20.0);
    tokio::spawn({ let h = hub.clone(); async move { h.run().await } });
    tokio::spawn(kuksa::run_kuksa_tls(hub.clone(), ep.clone(), 10.0, Some(p.ca.cert.clone())));
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let v = kuksa::get_value_tls(&ep, "Vehicle.Powertrain.TractionBattery.StateOfCharge.Displayed", Some(&p.ca.cert)).await.unwrap().unwrap();
    assert!(matches!(v.typed_value, Some(TypedValue::Float(x)) if x > 50.0 && x < 90.0), "{v:?}");
    // Plain HTTP/2 to the TLS port fails, and so does TLS that trusts another CA.
    assert!(kuksa::get_value(&format!("http://localhost:{port}"), "Vehicle.Speed").await.is_err());
    let other = pki::generate(&[]).unwrap();
    assert!(kuksa::get_value_tls(&ep, "Vehicle.Speed", Some(&other.ca.cert)).await.is_err());
}
