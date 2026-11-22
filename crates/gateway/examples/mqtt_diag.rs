//! MQTT: print telemetry and run one remote diagnostic request through the telematics path.
//!   cargo run -p gateway --example mqtt_diag -- 127.0.0.1:1883
//!   cargo run -p gateway --example mqtt_diag -- localhost:8883 --tls generated/certs   (backend client certificate)
use rumqttc::{AsyncClient, Event, MqttOptions, Packet, QoS};
use std::time::Duration;

#[tokio::main]
async fn main() {
    let a: Vec<String> = std::env::args().collect();
    let addr = a.get(1).cloned().unwrap_or_else(|| "127.0.0.1:1883".into());
    let (h, p) = addr.rsplit_once(':').unwrap();
    let vin = "XSDV0PLAT00000042";
    let mut o = MqttOptions::new("example-backend", h, p.parse::<u16>().unwrap());
    if let Some(dir) = a.iter().position(|x| x == "--tls").and_then(|i| a.get(i + 1)) {
        let rd = |f: &str| gateway::tls::read(&format!("{dir}/{f}")).unwrap();
        let cfg = gateway::tls::client_config(&rd("ca.pem"), Some((&rd("backend.pem"), &rd("backend.key")))).unwrap();
        o.set_transport(rumqttc::Transport::tls_with_config(rumqttc::TlsConfiguration::Rustls(cfg)));
    }
    let (c, mut ev) = AsyncClient::new(o, 16);
    c.subscribe(format!("vehicle/{vin}/telemetry"), QoS::AtLeastOnce).await.unwrap();
    c.subscribe(format!("vehicle/{vin}/diag/resp"), QoS::AtLeastOnce).await.unwrap();
    let mut asked = false;
    let end = tokio::time::Instant::now() + Duration::from_secs(12);
    while tokio::time::Instant::now() < end {
        if let Ok(Ok(e)) = tokio::time::timeout(Duration::from_secs(1), ev.poll()).await {
            match e {
                Event::Incoming(Packet::SubAck(_)) if !asked => {
                    asked = true;
                    let req = r#"{"id":"1","ecu":"bms","uds":"22 F1 90"}"#;
                    c.publish(format!("vehicle/{vin}/diag/req"), QoS::AtLeastOnce, false, req).await.unwrap();
                }
                Event::Incoming(Packet::Publish(m)) => println!("{}: {}", m.topic, String::from_utf8_lossy(&m.payload)),
                _ => {}
            }
        }
    }
}
