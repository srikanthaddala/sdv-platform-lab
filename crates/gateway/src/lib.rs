//! Protocol front ends for the twin. Each protocol is a pure, synchronous state machine (`uds`, `doip`, `xcp`,
//! `can`, `secoc`) with thin async transports on top, so the logic can be tested without sockets.
pub mod can;
pub mod capture;
pub mod doip;
pub mod everest;
pub mod hil;
pub mod hub;
pub mod kuksa;
pub mod net;
pub mod secoc;
pub mod security;
pub mod someip;
pub mod tls;
pub mod uds;
pub mod xcp;

use spec_model::Spec;
use std::sync::{Arc, OnceLock};

const EMBEDDED_SPEC: &str = include_str!("../../../spec/platform.yaml");

/// The platform spec compiled into the binary (so a release build is self-contained).
pub fn spec() -> Arc<Spec> {
    static S: OnceLock<Arc<Spec>> = OnceLock::new();
    S.get_or_init(|| {
        let s = Spec::parse(EMBEDDED_SPEC).expect("embedded spec parses");
        s.validate().expect("embedded spec is consistent");
        Arc::new(s)
    })
    .clone()
}
