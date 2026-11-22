# 0001: Reused projects, licences and maintenance

Checked 2026-11-22 against the GitHub API (licence, last push, archived flag) and the LICENSE files.
"Last push" is a proxy for maintenance, not a guarantee.

| Project | Role here | Licence | Last push | Verdict |
|---|---|---|---|---|
| EVerest/EVerest (was everest-core) | Charging stack (OCPP, ISO 15118, DIN 70121) | Apache-2.0 | 2026-11-21 | Use. Active. |
| EVerest/everest-demo | Dockerised SIL demo, our M3 starting point | Apache-2.0 | 2025-12-17 | Use, but 11 months quiet: pin an image tag and expect drift. |
| eclipse-kuksa/kuksa-databroker | VSS broker | Apache-2.0 | 2026-11-18 | Use. Active. |
| antmicro/renode | Virtual MCU ECUs (M4) | MIT (LICENSE file; GitHub reports NOASSERTION) | 2026-11-20 | Use. Active. |
| Eclipse Mosquitto | MQTT broker | EPL-2.0 OR BSD-3-Clause | 2026-11-19 | Use as a container, no linking. |
| eclipse-opensovd/opensovd | Diagnostics reference (SOVD) | Apache-2.0 | 2026-11-19 | Study only for now. |
| DiagVerse/diagnostic-vehicle-simulator | UDS/DoIP reference | MIT | 2026-09-23 | Study. 2 stars, scripted replay design, not a dependency. |
| HariKrishnaDukka/VeloSOVD | Rust UDS/DoIP reference | Apache-2.0 | 2026-11-19 | Study. 0 stars, own notes say conformance not established. |
| zombieCraig/ICSim | CAN security testing client | GPL-3.0 | 2025-09-18 | Run as an external tool only, never link or copy code (GPL). |
| luigiluz/yes-carla-can | CARLA to CAN reference | MIT | 2026-11-10 | Study. |
| eclipse-leda/leda | SDV runtime, QEMU images | Apache-2.0 | 2026-10-12 | Candidate for the later virtual-HPC tier. |

## Decisions
- Our own code is Apache-2.0 (workspace `license`), compatible with everything we link or embed.
- The UDS/DoIP/XCP code in the gateway is written from the standards, not copied from DiagVerse or VeloSOVD.
  Both are small, young projects and neither claims conformance.
- GPL tools (ICSim) are only ever started as separate processes.
- everest-demo is the only reused project with a maintenance warning. M3 pins a specific tag and records it.
