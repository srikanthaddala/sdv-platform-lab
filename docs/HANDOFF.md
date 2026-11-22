# SDV Platform Lab, Phase 2 (read this first)

Owner: Sri. Evidence, measurements and gaps: `docs/STATUS.md`. Plan: `docs/PHASE2_PLAN.md`. Overview: `README.md`.
Phase 1 (browser lab, the UI and reference model): a single-file browser lab
in `tests/reference/phase1-sdv-platform-lab.html`.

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
Renode 1.17 portable in `~/opt/renode`. KVM works. `vcan` is not loaded (needs root). `~/ref/everest-demo` is a reference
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
M0, M1, M2, M4 (ECU to plant stub), M5 done and checked. M3: IEC 61851 and ISO 15118-2 sessions against the real EVerest
charger with the twin as the car are verified. See STATUS.md for the exact result of the OCPP 2.0.1 run and for the open
gaps: twin-to-Renode over vcan (needs `sudo modprobe vcan` etc.), TLS on DoIP/MQTT/KUKSA, SOME/IP, MDF4/PCAP.

## Useful commands
```
cargo test --workspace
cargo test -p gateway --test renode_loop -- --ignored --nocapture      # ~90 s, needs Renode
cargo test -p gateway --test everest_live -- --ignored --nocapture     # needs compose/everest up
cargo test -p gateway --test kuksa -- --ignored                        # needs docker
cargo run --release -p fleet -- score --episodes 4000
```
