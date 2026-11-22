//! Deterministic scenario runs behind a plain C ABI, so they can be called from any wasm host without bindgen glue.
use twin_core::{Mode, Twin};

/// Run `ticks` steps of `dt` seconds in scenario `which` and return the state hash.
/// which: 0 drive cycle, 1 launch, 2 charge, 3 cycle with the cell and wheel-speed faults.
#[no_mangle]
pub extern "C" fn run_hash(seed: u64, which: u32, ticks: u32) -> u64 {
    let mut tw = Twin::new(seed);
    match which {
        1 => tw.set_mode(Mode::Launch),
        2 => {
            tw.s.soc = 0.5;
            tw.set_mode(Mode::Charge);
        }
        3 => {
            tw.f.cell_hot = true;
            tw.f.wss = true;
        }
        _ => {}
    }
    for _ in 0..ticks {
        tw.step(0.02);
    }
    tw.state_hash()
}

/// A few raw state values after a drive cycle, to catch differences the hash would only report as "different".
#[no_mangle]
pub extern "C" fn probe(which: u32, ticks: u32) -> f64 {
    let mut tw = Twin::new(1);
    for _ in 0..ticks {
        tw.step(0.02);
    }
    match which {
        0 => tw.s.v,
        1 => tw.s.soc,
        2 => tw.s.t_cell,
        3 => tw.s.steer,
        _ => tw.s.odo,
    }
}
