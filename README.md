# SDV Platform Lab, Phase 2

A Rust vehicle twin that behaves like a real EV for developing and testing charging, ML, cybersecurity and IoT tools.
The same physics runs in the browser (WebAssembly) and on a backend that speaks real vehicle protocols.

Open source under Apache-2.0. **Collaborators welcome**: see [CONTRIBUTING.md](CONTRIBUTING.md) for where help is
most wanted, and [docs/ROADMAP.md](docs/ROADMAP.md) for what works today and what comes next (real-hardware HIL,
Android Automotive HMI and cluster, ADAS simulators, camera/lidar/radar sensor ECUs, live fleets, security testing).

Read `docs/STATUS.md` first: what is done, how each claim is checked, what is not done.
`docs/PHASE2_PLAN.md` is the original plan; `docs/HANDOFF.md` is the hand-off for a new maintainer.

## Quick start

```
cargo test --workspace                       # fidelity contract, differential tests against the Phase 1 JS, protocols, fuzzing
cargo run -p xtask -- gen                    # generated/{platform.a2l, platform.dbc, vss.json, platform.json}
cargo run -p xtask -- web                    # build the WASM twin into web/ (needs: rustup target add wasm32-unknown-unknown;
                                             #   cargo install wasm-bindgen-cli --version 0.2.130)
cargo run --release -p gateway -- --web web  # backend + web client on http://127.0.0.1:8080 (--help for all options)
docker compose -f compose/docker-compose.yml up --build   # gateway + KUKSA databroker + Mosquitto, loopback only
```

Open `http://127.0.0.1:8080`: choose "Browser (WASM twin)" or "Gateway (backend twin)".

## Talking to the platform

| Interface | Default endpoint | Example client (Rust) |
|---|---|---|
| UDS over DoIP | `127.0.0.1:13400` | `cargo run -p gateway --example uds_doip` |
| XCP on UDP, A2L in `generated/` | `127.0.0.1:5555` | `cargo run -p gateway --example xcp_calibrate -- 127.0.0.1:5555 BMS_I_DIS_MAX 350` |
| VSS via Eclipse KUKSA | `127.0.0.1:55555` | `cargo run -p gateway --example vss_get` |
| MQTT telemetry and remote diagnostics | `127.0.0.1:1883` | `cargo run -p gateway --example mqtt_diag` |
| REST + WebSocket | `127.0.0.1:8080` | `curl http://127.0.0.1:8080/api/v1/signals` |
| CAN-FD with SecOC | `--can vcan0` | needs a vcan interface; HIL test verified, see STATUS.md |
| SOME/IP + SOME/IP-SD | UDP 30509 / 30490 (`--someip`) | see `crates/gateway/tests/someip_e2e.rs` |
| DoIP over TLS, MQTT mTLS, KUKSA TLS | 3496, 8883, 55555 (`compose/docker-compose.tls.yml`) | `--example uds_doip -- 127.0.0.1:3496 --tls generated/certs` |
| Recording (PCAP-NG, MDF4) | `POST /api/v1/record/start`, `/stop`, `GET /record/pcapng`, `/record/mdf4` | open in Wireshark or asammdf (`sdv-tools` image) |

## What else is here

| Path | What |
|---|---|
| `crates/twin-core` | The physics. No I/O, no clock; native and wasm32. |
| `crates/twin-sim` | Virtual clock, scenarios, fault and attack injection, bit-exact record and replay. `twin-sim list` |
| `crates/gateway` | Protocol front ends, the EVerest charger bridge, HIL receiver. |
| `crates/fleet` | Thousands of twins in parallel: labelled datasets and a detector scoring harness. `sdv-fleet score` |
| `crates/secoc-core`, `crates/bms-logic` | `no_std` code shared by the gateway and the ECU firmware. |
| `hil/firmware`, `hil/renode` | Rust firmware for a virtual BMS ECU, run in Renode on an emulated STM32H753. |
| `compose/everest`, `compose/ocpp` | A real EVerest charger (IEC 61851, or ISO 15118-2 with an OCPP 2.0.1 CSMS). |
| `web/` | Browser client. `?selftest=1` runs the WASM twin against the native result. |

## Licence

Apache License 2.0, see [LICENSE](LICENSE) and [NOTICE](NOTICE). Third-party projects used here keep their own licences; see
`docs/decisions/0001-reuse-licences.md`. EVerest, KUKSA, Mosquitto and Renode run as separate containers or processes.

## Safety

This is a simulation and test lab. It is not safety-certified and must not be used to control a real vehicle,
charger or battery. Protocol implementations are written from the standards but are not certified conformant.
