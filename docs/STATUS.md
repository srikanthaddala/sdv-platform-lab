# Status, evidence and gaps

Written 2026-11-22. Every claim below names the command that checks it. "Verified" means the check ran on this
machine and passed; anything not run says so.

## Milestones

| M | Deliverable | State | Check |
|---|---|---|---|
| M0 | `spec/platform.yaml` is the single source; generators; licence record | Done | `cargo run -p xtask -- check`, `cargo test -p xtask`, `docs/decisions/0001-reuse-licences.md` |
| M1 | Rust physics core, virtual clock, scenarios, faults, deterministic replay | Done | `cargo test -p twin-core -p twin-sim` |
| M2 | Gateway: UDS/DoIP, XCP, REST+WebSocket, MQTT, KUKSA, CAN-FD+SecOC, WASM browser client | Done, except TLS (see gaps). The Docker deployment (`compose/docker-compose.yml`) was brought up and all four Rust example clients ran against it | `cargo test -p gateway`, `cargo test -p wasm-check`, KUKSA via `-- --ignored`, `cargo run -p gateway --example uds_doip` etc. |
| M3 | Charging loop with a real EVerest charger | Done: IEC 61851 session, and an ISO 15118-2 AC session under an OCPP 2.0.1 CSMS (with ISO TLS off, see below) | `cargo test -p gateway --test everest_live -- --ignored`, `--test everest_ocpp_live -- --ignored` |
| M4 | Virtual ECUs in Renode | Done for ECU-to-plant-stub; **twin-to-ECU over vcan not run** (needs root once) | `cargo test -p gateway --test renode_loop -- --ignored` |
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

## Open gaps (not done)

- **Twin <-> Renode over vcan**: the script (`hil/renode/bms-vcan.resc`) and test (`hil_vcan.rs`) exist and compile but have
  never run, because creating `vcan0` needs root. Also unknown: whether Renode's emulation speed keeps up with the
  200 ms fail-safe when paced against a real-time twin.
- **TLS**: DoIP, MQTT and the KUKSA link are plaintext (KUKSA runs `--insecure`); XCP, DoIP and CAN have SecOC only on CAN.
  The browser lab shows TLS for these links; the backend does not implement it.
- **Not implemented from the Phase 1 lab**: SOME/IP and SOME/IP-SD on the wire, gPTP, MDF4/PCAP-NG export,
  3D view in the web client, the GPU (WebGPU) sweep (the WASM sweep replaces it).
- **Conformance**: DoIP, UDS and XCP are written from the standards and tested against ourselves and against the Phase 1
  behaviour, not against a certified tester. Python `doipclient` / `kuksa_client` interop was not tried (no Python in the
  project by decision); only the Rust clients and the real KUKSA databroker were.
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

- **ISO TLS is off.** The demo's cached Plug-and-Charge contract certificate has expired ("Local contract validation
  result: Expired", and the OCSP check cannot succeed offline), so with ISO TLS on the car pays by contract and
  authorisation never completes. `setup.sh` sets `tls_active: false` on the car, which makes it use external payment
  (EIM) with the RFID token. Plug and Charge, and TLS on the ISO link, are therefore **not** exercised.
- ISO 15118-2 only, not -20. OCPP Security Profile 1 only (no TLS or client certificates). Single phase.
- Only the car simulator's `iso_draw_power_regulated` path was driven; the unplug/resume and error paths of the ISO flow
  were not.
- The images are large (the EVerest manager image is 19.9 GB). `docker compose -f compose/ocpp/docker-compose.yml down`
  and `docker image rm` free it.
