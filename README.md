# SDV Platform Lab, Phase 2

A Rust vehicle twin that behaves like a real EV for testing charging, ML, cybersecurity and IoT tools.
Start with `docs/HANDOFF.md` (handoff and status) and `docs/PHASE2_PLAN.md` (full plan).

```
cargo run -p xtask -- check     # validate spec/platform.yaml
cargo run -p xtask -- gen       # emit generated/{platform.a2l, platform.dbc, vss.json, platform.json}
cargo test --workspace          # fidelity contract + differential test against the Phase 1 JS model
```
