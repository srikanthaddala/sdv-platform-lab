# Roadmap

Written 2026-12-11. "Works today" items are verified; see `docs/STATUS.md` for the command that checks each one.
Everything under "Next" is planned and not built. Contributions are welcome on any of it: open an issue first so we
can agree on the approach (see `CONTRIBUTING.md`).

## Works today

- **Digital twin**: one Rust physics core (drivetrain, battery, thermal, charging), bit-identical in the browser
  (WebAssembly) and on the backend gateway, about 300,000x real time on one core.
- **Many cars for data**: `sdv-fleet` generates thousands of labelled, deterministic drives with randomised driving,
  calibration, faults and attacks (5,000 two-minute drives in 0.2 s), plus a detector scoring harness.
- **Diagnostics and calibration**: UDS over DoIP (with TLS), XCP with an A2L file.
- **In-vehicle networking and security**: SOME/IP and SOME/IP-SD, CAN-FD with AUTOSAR SecOC, MACsec-style link
  protection, an IDS, and attack injection (spoofed torque, replay, discovery flood).
- **EV charging**: a real EVerest charger with IEC 61851, ISO 15118-2/-20, OCPP 2.0.1 (Security Profiles 1-3) and
  Plug and Charge, in a closed loop with the twin's battery.
- **SIL**: Rust BMS firmware on an emulated STM32H753 in Renode, in the loop with the twin over CAN-FD (vcan0).
- **Cloud and IoT**: COVESA VSS through Eclipse KUKSA, MQTT telemetry with remote diagnostics, REST and WebSocket.
- **Recording**: PCAP-NG (Wireshark) and MDF4 (asammdf).

## Next

### Real-hardware HIL
The CAN-FD path uses Linux SocketCAN, the same code that runs against Renode over vcan0. Goal: run the BMS firmware
on a real board (for example an STM32H7 Nucleo with a CAN-FD transceiver) through a USB CAN-FD adapter, and document
the wiring and timing. Not tested on hardware yet. Production ECUs from a supplier would additionally need their
message database, SecOC keys and rest-bus simulation, which are out of scope unless a contributor has them legally.

### HMI and instrument cluster
- **Cluster from VSS**: the twin already publishes VSS signals to KUKSA. A cluster or HMI that reads KUKSA (for
  example the cluster in the Eclipse SDV CarMate blueprint) should be able to show the twin's speed, power and SOC.
  To do: check the signal paths match and add a compose profile.
- **Android Automotive (AAOS) emulator**: feed the twin's signals into the emulator's Vehicle HAL so speed, gear,
  battery and charging state appear as native car properties in the AAOS HMI and cluster. Needs a VHAL bridge.
- **Mobile and IoT apps**: any app can already use REST, WebSocket, MQTT or KUKSA (an Android emulator reaches the
  host at 10.0.2.2). To do: a small sample app and a guide.

### ADAS and driving simulators
The twin accepts throttle, brake and steering over its API. To do: a bridge to an open driving simulator (CARLA,
esmini/OpenSCENARIO) so the simulator supplies the road, traffic and sensors while the twin supplies the powertrain,
battery and network, and an AEB function on the ADAS ECU (the `ADAS_AEB_TTC` calibration exists; the logic does not).

### Live fleet
Today the fleet runs offline for datasets. To do: several live twins at once (one gateway per car, or many cars in
one gateway), each with its own VIN and MQTT/KUKSA topics, for fleet back-end and OTA testing.

### Cybersecurity testing
More attacks (UDS brute force, DoIP routing abuse, SOME/IP spoofing, CAN bus-off), better IDS and ML detectors on
the labelled fleet data, and mapping the attack catalogue to ISO/SAE 21434 threat scenarios.

### From docs/STATUS.md
Conformance runs against certified testers, gPTP on a real interface, WebGPU inside the browser, faster-than-real-time
ECU pacing, DC and three-phase charging paths.
