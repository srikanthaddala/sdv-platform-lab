# Status, evidence and gaps

Written 2026-11-22. Every claim below names the command that checks it. "Verified" means the check ran on this
machine and passed; anything not run says so.

## Milestones

| M | Deliverable | State | Check |
|---|---|---|---|
| M0 | `spec/platform.yaml` is the single source; generators; licence record | Done | `cargo run -p xtask -- check`, `cargo test -p xtask`, `docs/decisions/0001-reuse-licences.md` |
| M1 | Rust physics core, virtual clock, scenarios, faults, deterministic replay | Done | `cargo test -p twin-core -p twin-sim` |
| M2 | Gateway: UDS/DoIP, XCP, REST+WebSocket, MQTT, KUKSA, CAN-FD+SecOC, WASM browser client | Done, except TLS (see gaps). The Docker deployment (`compose/docker-compose.yml`) was brought up and all four Rust example clients ran against it | `cargo test -p gateway`, `cargo test -p wasm-check`, KUKSA via `-- --ignored`, `cargo run -p gateway --example uds_doip` etc. |
| M3 | Charging loop with a real EVerest charger | Done: IEC 61851; ISO 15118-2 under OCPP 2.0.1 (SP1-3, RFID and Plug and Charge); ISO 15118-20 AC | `cargo test -p gateway --test everest_live -- --ignored`, `--test everest_ocpp_live -- --ignored` |
| M4 | Virtual ECUs in Renode | Done: ECU-to-plant-stub, and twin-to-ECU over vcan0 (verified 2026-11-23) | `cargo test -p gateway --test renode_loop -- --ignored`, `cargo test -p gateway --test hil_vcan -- --ignored --nocapture` |
| M5 | Fleet datasets, detector harness, fuzzing | Done | `cargo test -p fleet`, `cargo test -p gateway --test fuzz` |

## The fidelity contract (docs/PHASE2_PLAN.md section 4)

1. Determinism, including native vs WebAssembly: `crates/twin-core/tests/fidelity.rs`, `crates/wasm-check/tests/native_vs_wasm.rs`
   (bit-identical across four scenarios, and in Firefox: `web/?selftest=1`).
2. Conservation within 1 %: `fidelity.rs` (mechanical and electrical balance, drive cycle, launch, charging, SOC vs ledger).
3. Regression against Phase 1 within 2 %: `crates/twin-core/tests/differential.rs` runs the original JavaScript in the
   `boa` engine and compares 19 scenarios step by step to 1e-9; UDS behaviour is compared byte for byte in
   `crates/gateway/tests/uds_differential.rs`. Both harnesses are mutation-checked (a deliberate change fails them).
4. Virtual clock, lock-step: `twin-sim`; the gateway paces it against the wall clock.
5. Every fault has a physical effect and a DTC: `fidelity.rs::every_fault_changes_the_physics_and_sets_its_dtc`.

## Measured

| What | Result | Where |
|---|---|---|
| Twin step rate, one core | 15.6 M steps/s (312,000x real time) | `twin-sim bench` |
| Fleet, 12 cores | 5,000 episodes of 120 s in 0.19 s (27,000 episodes/s, 161 M steps/s) | `sdv-fleet generate` |
| 64x64 calibration sweep in the browser | 4,096 launches in 128 ms, WebAssembly, one thread | `web/?tab=gpu&autosweep=1` |
| Renode, two STM32H753 + CAN-FD, 12 s virtual | about 85 s wall | `renode_loop` test |

## Deliberate deviations from Phase 1 (all inactive at defaults, so parity holds)

- Charging derates with pack temperature (Phase 1 had no thermal limit while charging), and accepts an external
  charger offer and a measured delivered power. `Limiter::EvseOffer` is new.
- An external BMS ECU can replace the built-in BMS limits (`BmsExternal`).
- The charger CAN frame carries the computed phase current; Phase 1 put a constant 16 A on the wire while displaying the
  computed value.
- Not changed, but worth knowing: in Phase 1's model the "cell overtemperature" fault plateaus near 50 C at default
  cooling and never sets `P0A7E` (needs more than 53 C). It does with a weak pump (`TMS_PUMP_DUTY` 10).

## Findings that changed the design

- EVerest's car simulator treats a regulated draw of 0 A as "no limit", so a naive controller would pull the full
  offer exactly when the pack wants zero. The bridge pauses the session below 6 A (the IEC 61851 minimum) and resumes
  above it. Found by running against the real charger.
- Renode's STM32H7 SYSCFG model lacks the I/O compensation cell READY bit that the HAL waits for; the Renode scripts
  carry a one-line read hook. Without it the firmware spins forever.
- Headless Firefox screenshots fire at the `load` event, before async start-up; `sdv-gateway --dev` exposes a delay
  endpoint that the page uses (`?shot=1`) to hold the event.

## Second round (all verified on 2026-11-22)

| Item | Result | Check |
|---|---|---|
| TLS | DoIP over TLS on 3496 with tester client certificates; MQTT with mutual TLS (Mosquitto requires a client certificate); KUKSA gRPC over TLS. Plain DoIP on 13400 stays for tools without TLS. XCP stays plain UDP (the standard has no TLS binding). Verified in process and in the Docker deployment (`compose/docker-compose.tls.yml`) with the Rust examples | `--test tls`, `--test tls_live -- --ignored` |
| Plug and Charge | ISO 15118-2 over TLS, contract certificate from a freshly generated PKI (the demo bundle's had expired), local contract validation "Valid", authorised online by the CSMS, then the closed-loop derate | `PNC=1 ./setup.sh`, `SDV_PNC=1 ... everest_ocpp_live -- --ignored` |
| OCPP Security Profiles 2 and 3 | SP2 (WSS + password) with external payment, SP3 (WSS + client certificate) with Plug and Charge, each through the full closed-loop test | `SP=2 ./setup.sh`, `SP=3 PNC=1 ./setup.sh` |
| ISO 15118-20 AC | TLS 1.3 with vehicle certificates, AcChargeLoop messages, closed-loop derate (no OCPP in that EVerest configuration) | `ISO20=1 ./setup.sh`, `SDV_ISO20=1 ...` |
| SOME/IP + SOME/IP-SD | Spec-driven services, offers, Find, Subscribe/Ack/Nack with TTL, cyclic events from the twin, a SecOC-protected torque method that real packets can attack, per-source SD rate limiting and HPC saturation | `--test someip`, `--test someip_e2e` |
| Recording | PCAP-NG (CAN-FD, SOME/IP, DoIP over TCP, XCP, gPTP) and MDF4 signals, over REST (`/api/v1/record/...`), vehicle-time stamps. Dissected by Wireshark's tshark (UDS VIN request and reply, CAN-FD, PTP Sync/Follow_Up, SOME/IP with decode-as) and read by asammdf | `--test capture`; the `sdv-tools` image (tshark + asammdf) |
| 3D bench, WebGPU sweep | three.js bench with clickable components and live packets; a WebGL read-back self-test draws 26 % of the canvas. The WebGPU kernel cannot run in headless Firefox here, so the exact WGSL from `web/gpu.js` was run on the RTX 3090 through wgpu (Vulkan): it matches `twin_core::launch_time` within 5.8 ms over 12,288 launches | `web/?selftest=1`, `cargo test -p gpu-check -- --ignored` |

Found along the way: the demo's Plug-and-Charge contract certificate expired in March 2026; Josev's sample eMAID fails the
ISO 15118 check digit the CSMS enforces (fixed to `UKSWI1234567915`); Wireshark has no XCP dissector and does not bind
SOME/IP to port 30509 by default (use "Decode As"); a SOME/IP subscription to a wrong eventgroup used to cancel the
client's valid one (fixed, test added); subscription TTLs must run on wall time, not vehicle time, or a fast simulation
expires every client.

## Open gaps (not done)

- **gPTP on a real wire**: gPTP frames exist only in recordings; putting 802.1AS on an interface needs raw sockets (root).
- **WebGPU in a browser**: verified natively on the GPU, not inside a browser on this machine.
- **Conformance**: DoIP, UDS, XCP and SOME/IP are written from the standards and tested against ourselves, against the
  Phase 1 behaviour and with Wireshark's dissectors, not against a certified tester.
- The Phase 1 artifact was not modified.

## ISO 15118-2 and OCPP 2.0.1 (M3), what was run

Stack: `compose/ocpp` (`./setup.sh`): an EVerest charger with the EvseV2G (ISO 15118-2) and OCPP201 modules, a MaEVe CSMS
(OCPP 2.0.1, Security Profile 1, plain WebSocket), all on one private Docker network; only two loopback ports are
published. Test: `cargo test -p gateway --test everest_ocpp_live -- --ignored --nocapture` (34 s). Verified on 2026-11-22:

1. The charger connects to the CSMS as `cp001`; the CSMS records BootNotification, StatusNotification, Authorize and
   TransactionEvent messages (15 TransactionEvents in the run).
2. The twin, as the car, starts an ISO 15118-2 session through the car simulator: SLAC matching, then the V2G messages
   SupportedAppProtocol, SessionSetup, ServiceDiscovery, PaymentServiceSelection, Authorization. The RFID token the bridge
   presents is authorised through OCPP. State goes "Wait for Auth" -> "PrepareCharging" -> "Charging"; the charger's own
   power meter reads 3.50 kW (the profile offers 16 A on one phase).
3. A cell fault heats the twin's pack; the charger's meter derates (power below 60 % of baseline 14.9 s of wall time after
   the fault, 20x pacing), the car pauses the session (state "Car Paused", meter 0), the twin sets `P0A7E`.

Caveats, all real:

- In the default mode ISO TLS is off and the car pays by RFID (EIM). Plug and Charge, SP2/SP3 and ISO 15118-20 are the
  `PNC=1`, `SP=2|3` and `ISO20=1` modes, verified in the second round above. Single phase throughout.
- Only the car simulator's `iso_draw_power_regulated` path was driven; the unplug/resume and error paths of the ISO flow
  were not.
- The images are large (the EVerest manager image is 19.9 GB). `docker compose -f compose/ocpp/docker-compose.yml down`
  and `docker image rm` free it.

## Twin <-> Renode over vcan0 (verified 2026-11-23)
`cargo test -p gateway --test hil_vcan -- --ignored --nocapture` passes in about 250 s (needs vcan0, created once per boot).
The twin runs at real time (factor 1.0) against the BMS firmware in Renode: BmsLimits come back over vcan0, a calibration
written on the twin (BMS_I_DIS_MAX 600 -> 300) is applied by the ECU, and with `cell_hot` the firmware derates as the cell
passes 45 C (300 A at 46 C, 147 A at 50 C, 102 A at 51.6 C) and the vehicle follows. The 200 ms fail-safe was not a
problem at this pacing (`rejected=0` throughout); no pacing change was needed.
Two test-harness bugs were fixed to get there: Renode's console exits on stdin EOF (the child now gets an open pipe), and
the tokio runtime hung on exit because of the blocking CAN read (now shut down with `shutdown_background`).
Not covered: faster-than-real-time factors with the ECU.
