//! Read live vehicle signals from the KUKSA databroker (VSS).
//!   cargo run -p gateway --example vss_get -- http://127.0.0.1:55555
use gateway::kuksa::{self, pb::kuksa::val::v2::value::TypedValue};

#[tokio::main]
async fn main() {
    let ep = std::env::args().nth(1).unwrap_or_else(|| "http://127.0.0.1:55555".into());
    for path in ["Vehicle.Speed", "Vehicle.Powertrain.TractionBattery.StateOfCharge.Displayed", "Vehicle.Powertrain.TractionBattery.CurrentPower", "Vehicle.Private.VCU.ActiveLimiter"] {
        match kuksa::get_value(&ep, path).await {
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
