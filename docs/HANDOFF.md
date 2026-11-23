# SDV Platform Lab, Phase 2 (read this first)

Owner: Sri. Evidence, measurements and gaps: `docs/STATUS.md`. Plan: `docs/PHASE2_PLAN.md`. Overview: `README.md`.
Phase 1 (browser lab, the UI and reference model) is a single-file HTML app, kept verbatim as a test reference in
`tests/reference/phase1-sdv-platform-lab.html`.

## What this is
A simulated EV skateboard that behaves like a real vehicle when tools attach to it: commands in, sensor values and bus
traffic out, all produced by physics. For developing and testing charging, ML, cybersecurity and IoT solutions.
The IDS is an optional plug-in, not core.

## Decisions already made (do not re-litigate)
- Rust only. No Python written by us. Third-party tools may be run as external clients.
- Reuse, don't rebuild: EVerest (charging), KUKSA (VSS), Mosquitto, Renode, MaEVe (OCPP backend).
- One physics core for browser (WASM) and backend (native), bit-identical, with `spec/platform.yaml` as the single
  source of truth (parameters, signals, CAN messages, DIDs, DTCs are all generated or checked from it).
- Virtual clock, lock-step, deterministic with a seeded RNG. Hard real-time is not a goal.
- Deviations from the Phase 1 model are deliberate, listed in STATUS.md, and inactive at defaults.

## Rules
- No `sudo`, no package installs, no large image pulls without asking Sri first. (`sudo` needs a password here; ask Sri
  to run root steps with the `!` prefix.)
- The fidelity contract (plan section 4) is the definition of done for physics work: write the test first, and check
  that the harness can fail (the differential tests have mutation checks).
- Don't use `pkill -f` with a pattern that appears in your own command line: it kills your own shell. Use `pgrep -x`.
- Keep it small and checkable; Sri wants one active project with a finish line another person can verify.

## Machine
Ryzen 9 9900X (12 cores), 47 GB RAM, RTX 3090, Docker, Rust 1.98, wasm32 + thumbv7em targets, wasm-bindgen-cli 0.2.130.
Renode 1.17 portable in `~/opt/renode`. KVM works. `vcan0` needs root once per boot (see below). `~/ref/everest-demo` is a reference
clone. Firefox is the snap build: run headless with a profile under `~/snap/firefox/common` (see STATUS.md).

## Where things are
```
spec/platform.yaml        single source of truth          xtask/        generators: A2L, DBC, VSS, web build
crates/twin-core          physics                          crates/twin-sim   scenarios, replay
crates/gateway            protocols, hub, EVerest bridge   crates/fleet      datasets, detector harness
crates/secoc-core, bms-logic   no_std, shared with firmware   crates/wasm, wasm-check   browser twin and the proof
hil/firmware, hil/renode  virtual ECU                      compose/          docker stacks (main, everest, ocpp)
web/                      browser client                   tests/reference/  the Phase 1 JS, extracted verbatim
```

## State
All milestones and the second-round items (TLS, Plug and Charge, OCPP SP2/3, ISO 15118-20, SOME/IP, PCAP-NG/MDF4
recording, 3D bench, WebGPU sweep) are done and checked; see docs/STATUS.md. Twin-to-Renode over vcan0 is verified too (2026-11-23). It needs `sudo modprobe vcan && sudo ip link add dev vcan0 type vcan && sudo ip link set up vcan0`
once per boot, then `cargo test -p gateway --test hil_vcan -- --ignored --nocapture` (~250 s). Validation tools live in the `sdv-tools` image (tshark,
asammdf): keep it, Sri asked not to delete installed tools.

## Useful commands
```
cargo test --workspace
cargo test -p gateway --test renode_loop -- --ignored --nocapture      # ~90 s, needs Renode
cargo test -p gateway --test everest_live -- --ignored --nocapture     # needs compose/everest up
cargo test -p gateway --test kuksa -- --ignored                        # needs docker
cargo run --release -p fleet -- score --episodes 4000
```
