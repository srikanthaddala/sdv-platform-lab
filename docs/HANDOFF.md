# SDV Platform Lab, Phase 2 (read this first)

Owner: Sri. Full plan: `docs/PHASE2_PLAN.md`. Phase 1 (browser lab, the UI and reference model):
a single-file browser lab (read it with the Artifact tool, action "read").

## What we are building
A simulated EV skateboard that behaves like a real vehicle when tools attach to it: commands in, sensor values and bus
traffic out, all produced by physics (battery, thermal, motors, brakes, charging). Used to develop and test charging
tools, ML, cybersecurity and IoT solutions. The IDS is an optional plug-in, not core.

## Decisions already made (do not re-litigate)
- Rust only. No Python written by us. Third-party Python tools may be run as optional interop checks.
- Reuse, don't rebuild: EVerest (charging), KUKSA (VSS broker), Mosquitto (MQTT), Renode (virtual MCU ECUs).
  Build only: `twin-core` (physics), `twin-sim`, `gateway`, glue.
- One physics core for browser (WASM) and backend (native).
- Virtual clock, lock-step, deterministic with a seeded RNG. Hard real-time is not a goal.
- Finish line this quarter: M0-M3 (see plan). M4+ is stretch.

## Rules
- No `sudo`, no package installs, no Docker image pulls without asking Sri first (plan section 7 lists what is needed
  and when).
- Fidelity contract (plan section 4) is the definition of done for physics work. Write the test first.
- Keep it small: one milestone at a time, each ends in something runnable.
- Sri's constraint: one active project, finish line another person can check. Don't add scope.

## Machine
Ryzen 9 9900X (12 cores), 47 GB RAM, RTX 3090, Docker 29.7, Rust 1.98. `/dev/kvm` present (access untested).
Not installed: QEMU, Renode, wasm32 target, wasm-pack, protoc. `vcan` not loaded.

## Layout
```
crates/twin-core   pure physics, no I/O, wasm-compatible
crates/twin-sim    virtual clock, scenarios, fault injection, replay
crates/gateway     VSS, UDS/DoIP, XCP, MQTT, WebSocket, SocketCAN adapters
crates/wasm        wasm-bindgen wrapper for the browser
crates/fleet       many twins in parallel (ML data)
spec/              platform.yaml (single source of truth) + xtask generators
compose/           docker compose (EVerest, KUKSA, Mosquitto, twin)
hil/renode/        virtual ECU configs and firmware
plugins/           optional IDS, fuzzing, attacks
tests/ web/ docs/
```

## Status
Planning done. No code yet. Folder skeleton exists (empty dirs).

## Next: M0 checklist
- [ ] 1. Read the Phase 1 artifact. Extract components, links, 24 A2L parameters, signals, DTCs, model constants
      (M, CDA, GR, RW, AH...) into `spec/platform.yaml`.
- [ ] 2. Cargo workspace (`Cargo.toml`, the five crates, an `xtask` crate). `cargo build` and `cargo test` pass.
- [ ] 3. `xtask gen` emits A2L, VSS (yaml/json), DBC and a constants file from the spec. Add a test that the
      generated A2L parameters match the spec.
- [ ] 4. Licence and maintenance check (last commit date, licence, open issues) of EVerest, KUKSA, DiagVerse,
      VeloSOVD. Write results to `docs/decisions/0001-reuse-licences.md`.
- [ ] 5. Update this Status section and report to Sri.

## Then M1
Port the Phase 1 vehicle model (`step()`, `launchT()`, `impact()` in the artifact) into `twin-core`. First write tests
that pin the Phase 1 numbers (0-100 km/h, top speed, range at 100 km/h, AC charge 10-80 %) within 2 %.
