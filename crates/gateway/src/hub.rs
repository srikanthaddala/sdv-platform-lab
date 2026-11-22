//! The shared simulation. One lock-protected `Sim` is advanced by a pacing task and read or commanded by every
//! protocol front end. Time inside the simulation is virtual; the pacing task maps wall time to ticks.
use crate::doip::{DiagResult, DiagTarget};
use crate::security::{self, Attack, Links, Outcome};
use crate::uds::{self, UdsServer};
use crate::xcp::Slave;
use serde_json::{json, Value};
use spec_model::Spec;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tokio::sync::{broadcast, mpsc};
use twin_core::spec::{component_by_la, VIN};
use twin_core::Signal;
use twin_sim::{Command, CommandError, Recording, Scenario, Sim};

pub const DT: f64 = 0.02;
const MAX_TICKS_PER_LOOP: u64 = 5_000;

pub struct Inner {
    pub sim: Sim,
    pub uds: UdsServer,
    pub xcp: Slave,
    pub links: Links,
    pub factor: f64,
    pub paused: bool,
    pub scenario: Option<String>,
    pending: Vec<(u64, Command)>,
    seed: u64,
    next_telemetry_tick: u64,
}

pub struct Hub {
    pub spec: Arc<Spec>,
    inner: Mutex<Inner>,
    snapshots: broadcast::Sender<Arc<str>>,
    telemetry: Mutex<Option<mpsc::UnboundedSender<Value>>>,
    external: Mutex<serde_json::Map<String, Value>>,
    capture: Mutex<Option<crate::capture::Capture>>,
    last_capture: Mutex<Option<(Vec<u8>, Vec<u8>, u64, u64)>>,
}

impl Hub {
    pub fn new(seed: u64, factor: f64) -> Arc<Self> {
        let spec = crate::spec();
        let (tx, _) = broadcast::channel(16);
        Arc::new(Hub {
            inner: Mutex::new(Inner {
                sim: Sim::new(seed, DT),
                uds: UdsServer::new(spec.clone(), seed),
                xcp: Slave::default(),
                links: Links::new(&spec),
                factor,
                paused: false,
                scenario: None,
                pending: Vec::new(),
                seed,
                next_telemetry_tick: 0,
            }),
            spec,
            snapshots: tx,
            telemetry: Mutex::new(None),
            external: Mutex::new(serde_json::Map::new()),
            capture: Mutex::new(None),
            last_capture: Mutex::new(None),
        })
    }

    pub fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Arc<str>> {
        self.snapshots.subscribe()
    }

    pub fn telemetry_stream(&self) -> mpsc::UnboundedReceiver<Value> {
        let (tx, rx) = mpsc::unbounded_channel();
        *self.telemetry.lock().unwrap() = Some(tx);
        rx
    }

    // ---- commands -------------------------------------------------------------------------------------------

    pub fn command(&self, c: Command) -> Result<(), CommandError> {
        self.lock().sim.command(c)
    }

    pub fn set_factor(&self, f: f64) {
        self.lock().factor = f.clamp(0.0, 100_000.0);
    }
    pub fn set_paused(&self, p: bool) {
        self.lock().paused = p;
    }

    pub fn reset(&self) {
        let mut g = self.lock();
        let seed = g.seed;
        g.sim = Sim::new(seed, DT);
        g.uds = UdsServer::new(self.spec.clone(), seed);
        g.xcp = Slave::default();
        g.links = Links::new(&self.spec);
        g.pending.clear();
        g.scenario = None;
        g.next_telemetry_tick = 0;
    }

    /// Reset and queue a built-in scenario's commands on the virtual timeline.
    pub fn play(&self, name: &str) -> bool {
        let Some(sc) = Scenario::builtin(name) else { return false };
        self.reset();
        let mut g = self.lock();
        g.pending = sc.at.iter().map(|(t, c)| ((t / DT).round() as u64, c.clone())).collect();
        g.pending.sort_by_key(|(k, _)| *k);
        g.pending.reverse(); // pop from the back
        g.scenario = Some(sc.name);
        true
    }

    pub fn attack(&self, a: Attack) -> Outcome {
        let mut g = self.lock();
        let Inner { links, sim, .. } = &mut *g;
        security::run(links, sim, a)
    }

    pub fn set_link(&self, id: &str, on: bool) -> bool {
        let mut g = self.lock();
        let Inner { links, sim, .. } = &mut *g;
        links.set(sim, id, on)
    }

    // ---- protocols ------------------------------------------------------------------------------------------

    pub fn uds(&self, ecu: &str, req: &[u8]) -> Option<Vec<u8>> {
        let mut g = self.lock();
        let Inner { sim, uds, .. } = &mut *g;
        uds.request(sim, ecu, req)
    }

    pub fn uds_explained(&self, ecu: &str, req: &[u8]) -> (Option<Vec<u8>>, String) {
        let mut g = self.lock();
        let Inner { sim, uds, .. } = &mut *g;
        let r = uds.request(sim, ecu, req);
        let why = uds::explain(sim, uds, ecu, req, r.as_deref());
        (r, why)
    }

    pub fn xcp(&self, packet: &[u8]) -> Option<Vec<u8>> {
        let mut g = self.lock();
        let Inner { sim, xcp, .. } = &mut *g;
        xcp.handle(sim, &self.spec, packet)
    }

    pub fn recording(&self) -> Recording {
        self.lock().sim.recording()
    }

    // ---- views ----------------------------------------------------------------------------------------------

    pub fn signals_json(&self) -> Value {
        let g = self.lock();
        let mut m = serde_json::Map::new();
        for s in &self.spec.signals {
            if let Some(v) = g.sim.twin.signal(&s.source) {
                m.insert(s.path.clone(), match v {
                    Signal::Float(x) => json!(x),
                    Signal::Bool(b) => json!(b),
                    Signal::Text(t) => json!(t),
                });
            }
        }
        Value::Object(m)
    }

    pub fn snapshot(&self) -> Value {
        let g = self.lock();
        let tw = &g.sim.twin;
        let mut sig = serde_json::Map::new();
        for s in &self.spec.signals {
            if let Some(v) = tw.signal(&s.source) {
                sig.insert(s.path.clone(), match v {
                    Signal::Float(x) => json!(x),
                    Signal::Bool(b) => json!(b),
                    Signal::Text(t) => json!(t),
                });
            }
        }
        json!({
            "type": "state",
            "t": g.sim.time(),
            "tick": g.sim.tick,
            "mode": tw.mode,
            "factor": g.factor,
            "paused": g.paused,
            "scenario": g.scenario,
            "state": tw.s,
            "faults": tw.f,
            "signals": sig,
            "dtcs": tw.dtcs,
            "events": tw.events.iter().rev().take(20).collect::<Vec<_>>(),
            "links": g.links.0,
            "hash": format!("{:016x}", tw.state_hash()),
            "external": Value::Object(self.external.lock().unwrap().clone()),
        })
    }

    pub fn params_json(&self) -> Value {
        let g = self.lock();
        let list: Vec<Value> = twin_core::spec::PARAMS.iter().map(|p| json!({
            "name": p.name, "value": g.sim.twin.p.get(p.key), "default": p.default, "min": p.min, "max": p.max,
            "step": p.step, "unit": p.unit, "ecu": p.ecu, "desc": p.desc, "addr": format!("0x{:08X}", p.addr),
        })).collect();
        Value::Array(list)
    }

    pub fn impact_json(&self) -> Value {
        let g = self.lock();
        let base = twin_core::impact(&twin_core::Params::default(), twin_core::spec::MASS_KG);
        let now = twin_core::impact(&g.sim.twin.p, g.sim.twin.mass);
        Value::Array(now.iter().zip(base.iter()).map(|(n, b)| json!({
            "name": n.name, "unit": n.unit, "value": n.value, "default": b.value, "better": n.better,
        })).collect())
    }

    // ---- pacing ---------------------------------------------------------------------------------------------

    /// Advance the simulation by `ticks`, applying scheduled commands and emitting telemetry. Returns the number of
    /// telemetry messages produced.
    pub fn advance(&self, ticks: u64) {
        let mut g = self.lock();
        let tele = self.telemetry.lock().unwrap().clone();
        for _ in 0..ticks {
            while g.pending.last().is_some_and(|(k, _)| *k <= g.sim.tick) {
                let (_, c) = g.pending.pop().unwrap();
                let _ = g.sim.command(c);
            }
            g.sim.step();
            if let Some(c) = self.capture.lock().unwrap().as_mut() {
                c.on_step(&g.sim.twin);
            }
            if let Some(tx) = tele.as_ref() {
                if g.sim.tick >= g.next_telemetry_tick {
                    let period = (g.sim.twin.p.get(twin_core::Key::TCU_UPLOAD_S) / DT).round().max(1.0) as u64;
                    g.next_telemetry_tick = g.sim.tick + period;
                    let t = &g.sim.twin;
                    let _ = tx.send(json!({
                        "vin": VIN, "t": g.sim.time(), "speed_kmh": t.s.v * 3.6, "soc_pct": t.s.soc_shown * 100.0,
                        "pack_kw": t.s.p, "cell_max_c": t.s.t_cell, "limiter": t.s.limiter,
                        "dtc": t.dtcs.iter().filter(|d| d.active).map(|d| d.code.clone()).collect::<Vec<_>>(),
                    }));
                }
            }
        }
    }

    /// Run forever: map wall time to ticks at `factor`, and broadcast a snapshot about 10 times a second.
    pub async fn run(self: Arc<Self>) {
        let mut last = Instant::now();
        let mut owed = 0.0f64;
        let mut since_snapshot = Duration::ZERO;
        let mut tick = tokio::time::interval(Duration::from_millis(5));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tick.tick().await;
            let now = Instant::now();
            let wall = now - last;
            last = now;
            let (factor, paused) = {
                let g = self.lock();
                (g.factor, g.paused)
            };
            if !paused {
                owed += wall.as_secs_f64() * factor / DT;
                let n = (owed.floor() as u64).min(MAX_TICKS_PER_LOOP);
                owed -= n as f64;
                if owed > MAX_TICKS_PER_LOOP as f64 {
                    owed = 0.0; // cannot keep up; drop the backlog rather than spiral
                }
                if n > 0 {
                    self.advance(n);
                }
            }
            since_snapshot += wall;
            if since_snapshot >= Duration::from_millis(100) {
                since_snapshot = Duration::ZERO;
                if self.snapshots.receiver_count() > 0 {
                    let s: Arc<str> = self.snapshot().to_string().into();
                    let _ = self.snapshots.send(s);
                }
            }
        }
    }
}

/// DoIP diagnostic target: routes by logical address into the UDS server.
pub struct HubDiag(pub Arc<Hub>);

impl DiagTarget for HubDiag {
    fn diag(&mut self, _source: u16, target: u16, uds: &[u8]) -> DiagResult {
        let Some(c) = component_by_la(target as u32) else { return DiagResult::UnknownTarget };
        match self.0.uds(c.id, uds) {
            Some(r) => DiagResult::Response(r),
            None => DiagResult::NoResponse,
        }
    }
}

impl Hub {
    /// Attach extra, externally produced state to every snapshot (for example the charger bridge's view).
    pub fn set_external(&self, key: &str, value: Value) {
        self.external.lock().unwrap().insert(key.to_string(), value);
    }
}

impl Hub {
    /// Start recording (bus traffic to PCAP-NG, signals to MDF4). Replaces a recording in progress.
    pub fn start_capture(&self) {
        let t = self.lock().sim.time();
        *self.capture.lock().unwrap() = Some(crate::capture::Capture::new(&self.spec, t));
    }

    /// Stop recording. Returns (packets, MDF records); the files stay available from `last_capture`.
    pub fn stop_capture(&self) -> Option<(u64, u64)> {
        let c = self.capture.lock().unwrap().take()?;
        let r = (c.pcap.packets, c.mdf.count);
        *self.last_capture.lock().unwrap() = Some((c.pcap.bytes().to_vec(), c.mdf.to_bytes(), r.0, r.1));
        Some(r)
    }

    pub fn capturing(&self) -> bool {
        self.capture.lock().unwrap().is_some()
    }

    /// The last finished recording: (pcapng, mdf4, packets, records).
    pub fn last_capture(&self) -> Option<(Vec<u8>, Vec<u8>, u64, u64)> {
        self.last_capture.lock().unwrap().clone()
    }

    /// Add packets to the recording, if one is running. `f` gets the capture and the vehicle time.
    /// Never call this while holding the simulation lock.
    pub fn capture_with(&self, f: impl FnOnce(&mut crate::capture::Pcap, f64)) {
        if !self.capturing() {
            return;
        }
        let t = self.lock().sim.time();
        if let Some(c) = self.capture.lock().unwrap().as_mut() {
            f(&mut c.pcap, t);
        }
    }
}
