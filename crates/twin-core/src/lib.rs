//! Deterministic EV skateboard twin. Pure physics: no I/O, no wall clock, no OS randomness.
//! Compiles for native and wasm32 so the browser lab and the backend run the same model.
#![forbid(unsafe_code)]

pub mod impact;
pub mod model;
pub mod params;
pub mod rng;
pub mod signals;
pub mod spec;

pub use impact::{impact, launch_time, ImpactRow};
pub use model::{BmsExternal, Dtc, Event, Faults, Ledger, Limiter, Mode, Severity, State, Twin, UserInput};
pub use params::{ParamError, Params};
pub use signals::Signal;
pub use spec::Key;
