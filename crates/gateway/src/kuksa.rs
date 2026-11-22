//! Publishes the twin's VSS signals to an Eclipse KUKSA databroker (kuksa.val.v2), so any VSS client sees the vehicle.
//! The databroker must be started with the generated `vss.json` (`cargo run -p xtask -- gen`).
use crate::hub::Hub;
use serde_json::Value as Json;
use std::io;
use std::sync::Arc;
use std::time::Duration;

pub mod pb {
    pub mod kuksa {
        pub mod val {
            pub mod v2 {
                tonic::include_proto!("kuksa.val.v2");
            }
        }
    }
}
use pb::kuksa::val::v2 as v2;
use v2::val_client::ValClient;
use v2::{signal_id, value::TypedValue, Datapoint, PublishValueRequest, SignalId, Value};

fn to_value(dtype: &str, j: &Json) -> Option<Value> {
    let tv = match (dtype, j) {
        ("float", Json::Number(n)) => TypedValue::Float(n.as_f64()? as f32),
        ("bool", Json::Bool(b)) => TypedValue::Bool(*b),
        ("string", Json::String(s)) => TypedValue::String(s.clone()),
        _ => return None,
    };
    Some(Value { typed_value: Some(tv) })
}

/// Publish every signal once. Returns how many the databroker accepted.
pub async fn publish_all(client: &mut ValClient<tonic::transport::Channel>, hub: &Hub) -> usize {
    let signals = hub.signals_json();
    let mut ok = 0;
    for s in &hub.spec.signals {
        let Some(v) = signals.get(&s.path).and_then(|j| to_value(&s.dtype, j)) else { continue };
        let req = PublishValueRequest {
            signal_id: Some(SignalId { signal: Some(signal_id::Signal::Path(s.path.clone())) }),
            data_point: Some(Datapoint { timestamp: None, value: Some(v) }),
        };
        if client.publish_value(req).await.is_ok() {
            ok += 1;
        }
    }
    ok
}

/// Keep publishing at `hz` until the process ends; reconnects if the databroker restarts.
/// Connect, over TLS when `ca_pem` is given (the endpoint is then `https://host:port`).
pub async fn connect(endpoint: &str, ca_pem: Option<&str>) -> Result<ValClient<tonic::transport::Channel>, String> {
    use tonic::transport::{Certificate, ClientTlsConfig, Endpoint};
    crate::tls::install_crypto();
    let mut ep = Endpoint::from_shared(endpoint.to_string()).map_err(|e| e.to_string())?;
    if let Some(ca) = ca_pem {
        let host = ep.uri().host().unwrap_or("localhost").to_string();
        ep = ep.tls_config(ClientTlsConfig::new().ca_certificate(Certificate::from_pem(ca)).domain_name(host)).map_err(|e| e.to_string())?;
    }
    ep.connect().await.map(ValClient::new).map_err(|e| e.to_string())
}

pub async fn run_kuksa(hub: Arc<Hub>, endpoint: String, hz: f64) -> io::Result<()> {
    run_kuksa_tls(hub, endpoint, hz, None).await
}

pub async fn run_kuksa_tls(hub: Arc<Hub>, endpoint: String, hz: f64, ca_pem: Option<String>) -> io::Result<()> {
    let period = Duration::from_secs_f64(1.0 / hz.max(0.1));
    loop {
        match connect(&endpoint, ca_pem.as_deref()).await {
            Ok(mut client) => {
                let mut tick = tokio::time::interval(period);
                loop {
                    tick.tick().await;
                    if publish_all(&mut client, &hub).await == 0 {
                        break; // nothing accepted: broker gone or VSS file wrong, reconnect
                    }
                }
            }
            Err(_) => {}
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

/// Read one signal back from the databroker (used by tests and tools).
pub async fn get_value(endpoint: &str, path: &str) -> Result<Option<Value>, tonic::Status> {
    get_value_tls(endpoint, path, None).await
}

pub async fn get_value_tls(endpoint: &str, path: &str, ca_pem: Option<&str>) -> Result<Option<Value>, tonic::Status> {
    let mut c = connect(endpoint, ca_pem).await.map_err(tonic::Status::unavailable)?;
    let r = c.get_value(v2::GetValueRequest {
        signal_id: Some(SignalId { signal: Some(signal_id::Signal::Path(path.to_string())) }),
    }).await?;
    Ok(r.into_inner().data_point.and_then(|d| d.value))
}
