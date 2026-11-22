# SDV Platform Lab, Phase 2 plan

Status: approved and built, 2026-11-22. This file is the plan as approved; docs/STATUS.md records what was actually delivered, how
each claim is checked, and where reality differed from the plan (notably: IDS stayed optional, the calibration gate and the MCP
server were dropped when the scope was re-cut around a simulator that feeds back like a real vehicle, and ISO 15118 / OCPP needed
ISO TLS off because the demo's contract certificate has expired).

## 1. Goal

A simulated EV skateboard that behaves like a real vehicle when you attach tools to it, so you can develop and test
charging tools, ML solutions, cybersecurity tools and other IoT work without a car.

"Behaves like a real vehicle" means: actuator commands go in, sensor values and bus traffic come out, and every
number is produced by the physics (battery, thermal, motors, brakes, charging), not by scripted replies. Faults
change the physics, and the physics changes the faults.

Phase 1 (browser lab, a single-file browser lab) stays as the front end.

## 2. Build vs reuse

Searched 2026-11-22 (one search per topic; licences and maintenance not yet verified, see M0).

| Need | Reuse | Build |
|---|---|---|
| Charging stack (OCPP 1.6/2.0.1/2.1, ISO 15118-2/-20, DIN 70121) | EVerest (Apache 2.0) + everest-demo Docker SIL | Physics-driven EV side that feeds it |
| Diagnostics server | Study DiagVerse and VeloSOVD (Rust) | Thin UDS/DoIP/XCP layer bound to twin state |
| Signal broker | Eclipse KUKSA databroker (VSS) | Adapter only |
| Telemetry | Mosquitto | none |
| Virtual MCU ECUs | Renode (CAN/CAN-FD to vcan) | Firmware images, bridge config |
| Fuzzers / CAN tools | ICSim, CaringCaribou, ProtoCrawler | none, used as clients |
| Whole-vehicle physics + real protocols in one closed loop | nothing found | **twin-core**, gateway |

Unverified: how capable EVerest's own EV-side simulator really is. M3 starts by reading its code.

## 3. Architecture

```
            browser lab (WASM twin-core, same model)
                         |
 tools --> gateway (Rust, tokio) --> twin-sim (Rust, virtual clock, lock-step)
 KUKSA <---- VSS            |              |
 EVerest <-- ISO 15118/OCPP | fault + attack injection
 Mosquitto <- MQTT          |
 Renode ECUs <-- vcan ------+   (Tier 1)
 QEMU/KVM HPC (later)           (Tier 2)
```

- `crates/twin-core`: pure no-std-friendly physics. No I/O, no clock, no randomness except a seeded RNG. Compiles
  to native and to wasm32.
- `crates/twin-sim`: scheduler with a virtual clock, scenario runner, fault injector, deterministic record/replay.
- `crates/gateway`: protocol adapters (VSS gRPC, UDS over DoIP, XCP, MQTT, WebSocket, SocketCAN).
- `crates/wasm`: wasm-bindgen wrapper so the browser runs the same core.
- `crates/fleet`: many twins in parallel for ML data generation (CPU first, GPU only if profiling shows a need).
- `spec/platform.yaml`: single source of truth (components, links, parameters, signals, DTCs). A generator produces
  A2L, VSS, DBC and constants. The browser constants today are hand-written and can drift.

Language: Rust throughout, no Python written by us. C would not be faster for this workload. One core for browser
and backend removes the JS/backend drift.

- Spec generators (A2L, VSS, DBC, constants) are a Rust `xtask` crate reading `platform.yaml` with serde.
- Tests, scenario scripts, fuzz/attack plug-ins and example clients are Rust (`tests/`, `examples/`).
- Client crates: `tonic` (KUKSA gRPC), `rumqttc` (MQTT), `socketcan`, `tokio-tungstenite` (WebSocket), own small
  DoIP/UDS/XCP client modules in the gateway crate (shared by server and tests).
- Python appears only as unmodified third-party tools we run but do not write (CaringCaribou, EVerest/KUKSA
  tooling if it ships Python). They are optional interop checks, never a dependency of the build.

## 4. Fidelity contract

Defined up front so "real" is testable:

1. Determinism: same seed + same inputs gives bit-identical traces (native vs wasm checked in CI).
2. Conservation: battery power = mechanical power + losses within 1 % over any scenario.
3. Regression: twin-core reproduces the Phase 1 JS numbers (0-100 km/h, range, charge time) within 2 %.
4. Time: virtual clock in lock-step. Real-time pacing is optional, hard real-time is not a goal.
5. Faults: every injected fault has a physical effect and a DTC, never just a flag.

## 5. Milestones

Each one ends in something another person can run.

| M | Deliverable | Done when |
|---|---|---|
| M0 | Spec + toolchain | `platform.yaml` validates. Generators emit A2L/VSS/DBC. Rust workspace builds. Licences of reused projects recorded in `docs/decisions/`. |
| M1 | twin-core + twin-sim | Fidelity checks 1-3 pass. Drive cycle, launch and charge scenarios run headless. Replay is bit-exact. |
| M2 | gateway | Rust example clients work: VSS subscribe, UDS over DoIP (VIN, DTCs), XCP read/write of an A2L parameter, MQTT telemetry. Optional: the stock Python `doipclient`/`kuksa_client` also connect (interop check only). Browser lab switches to the WASM core. |
| M3 | Charging loop | EVerest charger + twin as EV run a real ISO 15118 / OCPP 2.0.1 session. Heating the battery makes the session derate. |
| M4 | Renode ECUs | Zone/BMS firmware in Renode talks CAN-FD on vcan, driven by the twin. |
| M5 | Fleet + plug-ins | N parallel twins produce labelled datasets. Optional IDS, fuzzing and attack plug-ins in `plugins/`. |
| Later | QEMU/KVM virtual HPC, real ECUs over SocketCAN | |

Finish line for this quarter: M0-M3. Check: someone runs `docker compose up`, starts a charging session, heats the
battery and sees the derate in the session and in the browser.

## 6. Virtual hardware on this machine

Checked: Ryzen 9 9900X (12 cores, AMD-V), 47 GB RAM, RTX 3090, `/dev/kvm` present, Docker 29.7, Rust 1.98.
Not installed: QEMU, Renode, wasm32 target, wasm-pack, protoc. `vcan` not loaded. KVM access for this user is untested.

- Tier 0 software-in-the-loop: fine.
- Tier 1 Renode MCU ECUs: 4-8 instances expected to be comfortable.
- Tier 2 QEMU/KVM Linux guest: fine. Android Automotive on Cuttlefish: heavy, later.
- Not possible: cycle-accurate automotive SoCs, commercial AUTOSAR virtual ECUs.

## 7. Needs your approval before I do it

- `sudo` to install QEMU, load `vcan`, and add `/dev/kvm` access (needed from M3/M4, not for M0-M2).
- `rustup target add wasm32-unknown-unknown`, `cargo install wasm-pack`, protoc (needed for M2). `tonic-build`
  needs protoc, or I vendor a pure-Rust protoc to avoid the system install.
- Pulling Docker images (EVerest, KUKSA, Mosquitto) at M2/M3.

## 8. Risks

- Scope: this is large for 20-ish protected hours per quarter. M0-M3 is the cut line, M4+ is stretch.
- EVerest integration effort is unknown until its EV-side interface is read.
- Porting the JS model can expose bugs in it; checks 2 and 3 may disagree until one side is fixed.
- XCP and DoIP are implemented from the standards by us, so conformance is "works with common Python clients",
  not certified.

## 9. Next step

M0, starting with `spec/platform.yaml` extracted from the Phase 1 page, then the workspace skeleton and the
licence/maintenance check of EVerest, KUKSA, DiagVerse and VeloSOVD.
