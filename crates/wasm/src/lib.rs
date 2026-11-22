//! JavaScript API over the twin. Everything crosses the boundary as JSON strings so the page needs no glue types.
use serde::Serialize;
use spec_model::Spec;
use twin_core::spec::PARAMS;
use twin_core::{Mode, Twin};
use twin_sim::{apply, Command};
use wasm_bindgen::prelude::*;

const SPEC_YAML: &str = include_str!("../../../spec/platform.yaml");

fn json<T: Serialize>(v: &T) -> String {
    serde_json::to_string(v).unwrap_or_else(|e| format!("{{\"error\":\"{e}\"}}"))
}

#[wasm_bindgen]
pub struct WasmTwin {
    twin: Twin,
    spec: Spec,
}

#[wasm_bindgen]
impl WasmTwin {
    #[wasm_bindgen(constructor)]
    pub fn new(seed: u32) -> WasmTwin {
        WasmTwin { twin: Twin::new(seed as u64), spec: Spec::parse(SPEC_YAML).expect("embedded spec") }
    }

    /// Advance `n` steps of `dt` seconds.
    pub fn step(&mut self, n: u32, dt: f64) {
        for _ in 0..n {
            self.twin.step(dt);
        }
    }

    /// Apply a `twin_sim::Command` given as JSON, e.g. `{"cmd":"set_mode","mode":"launch"}`.
    /// Returns "ok" or an error message.
    pub fn command(&mut self, cmd_json: &str) -> String {
        match serde_json::from_str::<Command>(cmd_json) {
            Ok(c) => match apply(&mut self.twin, &c) {
                Ok(()) => "ok".into(),
                Err(e) => format!("{e:?}"),
            },
            Err(e) => format!("bad command: {e}"),
        }
    }

    pub fn set_mode(&mut self, mode: &str) -> bool {
        let m = match mode {
            "cycle" => Mode::Cycle,
            "launch" => Mode::Launch,
            "manual" => Mode::Manual,
            "charge" => Mode::Charge,
            _ => return false,
        };
        self.twin.set_mode(m);
        true
    }

    pub fn state(&self) -> String {
        json(&self.twin.s)
    }

    /// `{ "Vehicle.Speed": 12.3, ... }` for every VSS signal in the spec.
    pub fn signals(&self) -> String {
        let mut m = serde_json::Map::new();
        for (d, v) in self.twin.signals() {
            m.insert(d.path.to_string(), serde_json::to_value(v).unwrap());
        }
        json(&m)
    }

    pub fn dtcs(&self) -> String {
        json(&self.twin.dtcs)
    }
    pub fn events(&self) -> String {
        json(&self.twin.events)
    }
    pub fn faults(&self) -> String {
        json(&self.twin.f)
    }

    /// Calibration table with current values, limits and A2L addresses.
    pub fn params(&self) -> String {
        let list: Vec<_> = PARAMS.iter().map(|p| serde_json::json!({
            "name": p.name, "value": self.twin.p.get(p.key), "default": p.default, "min": p.min, "max": p.max,
            "step": p.step, "unit": p.unit, "ecu": p.ecu, "desc": p.desc, "addr": format!("0x{:08X}", p.addr),
        })).collect();
        json(&list)
    }

    /// System impact of the current calibration against the defaults.
    pub fn impact(&self) -> String {
        let base = twin_core::impact(&twin_core::Params::default(), twin_core::spec::MASS_KG);
        let now = twin_core::impact(&self.twin.p, self.twin.mass);
        let list: Vec<_> = now.iter().zip(base.iter()).map(|(n, b)| serde_json::json!({
            "name": n.name, "unit": n.unit, "value": n.value, "default": b.value, "better": n.better,
        })).collect();
        json(&list)
    }

    /// 0-100 km/h time for a calibration, the kernel of the sweep.
    pub fn launch_time(&self, i_dis: f64, tq_f: f64, tq_r: f64, v_max: f64, mass: f64) -> f64 {
        twin_core::launch_time(i_dis, tq_f, tq_r, v_max, mass)
    }

    /// 2-D calibration sweep of 0-100 km/h time. `x` and `y` index [BMS_I_DIS_MAX, MCUF_TQ_MAX, MCUR_TQ_MAX, VCU_V_MAX, mass].
    pub fn sweep(&self, x: u32, y: u32, n: u32) -> Vec<f32> {
        const RANGE: [(f64, f64); 5] = [(50.0, 800.0), (0.0, 400.0), (0.0, 500.0), (30.0, 250.0), (1500.0, 3000.0)];
        let p = &self.twin.p;
        use twin_core::Key::*;
        let base = [p.get(BMS_I_DIS_MAX), p.get(MCUF_TQ_MAX), p.get(MCUR_TQ_MAX), p.get(VCU_V_MAX), self.twin.mass];
        let (x, y) = (x.min(4) as usize, y.min(4) as usize);
        let mut out = Vec::with_capacity((n * n) as usize);
        for j in 0..n {
            for i in 0..n {
                let mut q = base;
                q[x] = RANGE[x].0 + (RANGE[x].1 - RANGE[x].0) * i as f64 / (n - 1).max(1) as f64;
                q[y] = RANGE[y].0 + (RANGE[y].1 - RANGE[y].0) * j as f64 / (n - 1).max(1) as f64;
                out.push(twin_core::launch_time(q[0], q[1], q[2], q[3], q[4]) as f32);
            }
        }
        out
    }

    pub fn hash(&self) -> String {
        format!("{:016x}", self.twin.state_hash())
    }

    /// The whole platform description (components, links, parameters, signals) for drawing the UI.
    pub fn platform(&self) -> String {
        json(&self.spec)
    }
}
