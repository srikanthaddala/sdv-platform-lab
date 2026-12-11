# Contributing

Thanks for your interest. This project is a Rust vehicle twin for building and testing charging, diagnostics,
security, ML and IoT tools against real automotive protocols. Contributions of every size are welcome.

## Where help is most wanted

These are the open gaps from `docs/STATUS.md`, plus areas where experience from the field matters most:

- **Conformance**: run DoIP, UDS, XCP or SOME/IP against a certified or commercial tester and report what differs.
- **gPTP (IEEE 802.1AS) on a real interface**: today gPTP frames exist only in recordings.
- **WebGPU in the browser**: the sweep kernel is verified natively (wgpu/Vulkan), not yet inside a browser.
- **Faster-than-real-time HIL**: pace the Renode ECU above 1x without tripping its fail-safe.
- **EV charging**: ISO 15118 unplug/resume and error paths, DC charging, three-phase AC.
- **More ECUs and firmware** in Renode, and more scenarios, faults and attacks.
- **ML on fleet data**: better detectors for the `sdv-fleet score` harness (spoofed torque and replayed SOC are undetected today).

The bigger directions (HMI and cluster, Android Automotive, ADAS simulators, live fleet, real-hardware HIL) are in
`docs/ROADMAP.md`.

If you want to take one on, open an issue first so we can agree on the approach.

## Ground rules

- **Rust** for code in this repository. Third-party tools (EVerest, KUKSA, Mosquitto, Renode, Wireshark, asammdf)
  run as external processes or containers.
- **Reuse before building**: check `docs/decisions/0001-reuse-licences.md`. GPL tools are only ever run as separate
  processes, never linked or copied.
- **Evidence over claims**: every behaviour in `docs/STATUS.md` names the command that checks it. New features should
  come with a test, and a change that alters the physics must keep the fidelity contract (determinism,
  conservation within 1 %, regression against Phase 1).
- `spec/platform.yaml` is the single source of truth. Change the spec, then `cargo run -p xtask -- gen`.

## Workflow

1. Fork, create a branch, make the change.
2. `cargo fmt`, `cargo clippy --workspace`, `cargo test --workspace`.
3. If you touched a live path (EVerest, KUKSA, Renode), run the matching `-- --ignored` test and say so in the PR.
4. Open a pull request describing what changed and how you checked it.

## Licence

By contributing you agree that your contribution is licensed under the Apache License 2.0, like the rest of the project.
