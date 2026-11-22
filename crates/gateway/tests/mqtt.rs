//! MQTT bridge against an embedded broker: telemetry out, diagnostic requests in.
use gateway::hub::Hub;
use gateway::net;
use rumqttc::{AsyncClient, Event, MqttOptions, Packet, QoS};
use serde_json::{json, Value};
use std::time::Duration;

const BROKER: &str = r#"
id = 0
[router]
id = 0
max_connections = 20
max_outgoing_packet_count = 200
max_segment_size = 104857600
max_segment_count = 10
[v4.1]
name = "v4-1"
listen = "127.0.0.1:PORT"
next_connection_delay_ms = 1
[v4.1.connections]
connection_timeout_ms = 60000
max_payload_size = 20480
max_inflight_count = 100
dynamic_filters = true
"#;

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

fn start_broker(port: u16) {
    let cfg = config::Config::builder()
        .add_source(config::File::from_str(&BROKER.replace("PORT", &port.to_string()), config::FileFormat::Toml))
        .build()
        .unwrap();
    let cfg: rumqttd::Config = cfg.try_deserialize().unwrap();
    std::thread::spawn(move || {
        let mut b = rumqttd::Broker::new(cfg);
        let _ = b.start();
    });
}

#[tokio::test(flavor = "multi_thread")]
async fn telemetry_is_published_and_diagnostics_answered_over_mqtt() {
    let port = free_port();
    start_broker(port);
    tokio::time::sleep(Duration::from_millis(500)).await;

    let hub = Hub::new(1, 50.0); // 50x: the 5 s virtual upload period is 100 ms of wall time
    tokio::spawn({ let h = hub.clone(); async move { h.run().await } });
    tokio::spawn(net::run_mqtt(hub.clone(), "127.0.0.1".into(), port));

    // A backend client: subscribe to telemetry and responses, send a diagnostic request.
    let mut o = MqttOptions::new("backend", "127.0.0.1", port);
    o.set_keep_alive(Duration::from_secs(5));
    let (client, mut ev) = AsyncClient::new(o, 32);
    let vin = "XSDV0PLAT00000042";
    client.subscribe(format!("vehicle/{vin}/telemetry"), QoS::AtLeastOnce).await.unwrap();
    client.subscribe(format!("vehicle/{vin}/diag/resp"), QoS::AtLeastOnce).await.unwrap();
    let (mut tele, mut resp) = (None::<Value>, None::<Value>);
    let mut asked = false;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    while (tele.is_none() || resp.is_none()) && tokio::time::Instant::now() < deadline {
        let Ok(Ok(e)) = tokio::time::timeout(Duration::from_millis(500), ev.poll()).await else { continue };
        match e {
            Event::Incoming(Packet::SubAck(_)) if !asked => {
                asked = true;
                tokio::time::sleep(Duration::from_millis(300)).await; // let the gateway finish subscribing
                let req = json!({"id": "t1", "ecu": "bms", "uds": "22 F1 90"});
                client.publish(format!("vehicle/{vin}/diag/req"), QoS::AtLeastOnce, false, req.to_string()).await.unwrap();
            }
            Event::Incoming(Packet::Publish(p)) => {
                let v: Value = serde_json::from_slice(&p.payload).unwrap();
                if p.topic.ends_with("/telemetry") { tele = Some(v) } else { resp = Some(v) }
            }
            _ => {}
        }
    }
    let tele = tele.expect("telemetry published");
    assert_eq!(tele["vin"], vin);
    assert!(tele["soc_pct"].as_f64().unwrap() > 50.0 && tele["dtc"].is_array());
    let resp = resp.expect("diagnostic response published");
    assert_eq!(resp["id"], "t1");
    assert!(resp["uds"].as_str().unwrap().starts_with("62 F1 90"), "{resp}");
}
