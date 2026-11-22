//! Read live vehicle signals from the KUKSA databroker (VSS).
//!   cargo run -p gateway --example vss_get -- http://127.0.0.1:55555
//!   cargo run -p gateway --example vss_get -- https://localhost:55555 --ca generated/certs/ca.pem
use gateway::kuksa::{self, pb::kuksa::val::v2::value::TypedValue};

#[tokio::main]
async fn main() {
    let a: Vec<String> = std::env::args().collect();
    let ep = a.get(1).cloned().unwrap_or_else(|| "http://127.0.0.1:55555".into());
    let ca = a.iter().position(|x| x == "--ca").and_then(|i| a.get(i + 1)).map(|f| gateway::tls::read(f).unwrap());
    for path in ["Vehicle.Speed", "Vehicle.Powertrain.TractionBattery.StateOfCharge.Displayed", "Vehicle.Powertrain.TractionBattery.CurrentPower", "Vehicle.Private.VCU.ActiveLimiter"] {
        match kuksa::get_value_tls(&ep, path, ca.as_deref()).await {
            Ok(Some(v)) => match v.typed_value {
                Some(TypedValue::Float(f)) => println!("{path} = {f:.2}"),
                Some(TypedValue::String(s)) => println!("{path} = {s}"),
                other => println!("{path} = {other:?}"),
            },
            Ok(None) => println!("{path} has no value yet"),
            Err(e) => println!("{path}: {e}"),
        }
    }
}
