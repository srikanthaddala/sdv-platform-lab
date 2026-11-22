//! Fidelity check 1, cross-platform half: the browser (wasm32) and the backend (native) must produce bit-identical
//! traces. The wasm module is built here and executed in the `wasmi` interpreter.
use std::path::PathBuf;
use std::process::Command;
use wasmi::{Engine, Linker, Module, Store};

fn build_wasm() -> Vec<u8> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    // A separate target dir so this does not wait on the lock held by the outer `cargo test`.
    let target = root.join("target/wasm-nested");
    let out = Command::new(env!("CARGO"))
        .args(["build", "--release", "--target", "wasm32-unknown-unknown", "-p", "wasm-check", "--target-dir"])
        .arg(&target)
        .current_dir(&root)
        .output()
        .expect("cargo runs");
    assert!(out.status.success(), "wasm build failed (is the wasm32-unknown-unknown target installed?):\n{}", String::from_utf8_lossy(&out.stderr));
    std::fs::read(target.join("wasm32-unknown-unknown/release/wasm_check.wasm")).unwrap()
}

struct Wasm {
    store: Store<()>,
    run_hash: wasmi::TypedFunc<(u64, u32, u32), u64>,
    probe: wasmi::TypedFunc<(u32, u32), f64>,
}

fn load() -> Wasm {
    let bytes = build_wasm();
    let engine = Engine::default();
    let module = Module::new(&engine, &bytes[..]).expect("valid wasm");
    let mut store = Store::new(&engine, ());
    let linker = <Linker<()>>::new(&engine);
    let inst = linker.instantiate_and_start(&mut store, &module).expect("instantiates with no imports");
    let run_hash = inst.get_typed_func::<(u64, u32, u32), u64>(&store, "run_hash").unwrap();
    let probe = inst.get_typed_func::<(u32, u32), f64>(&store, "probe").unwrap();
    Wasm { store, run_hash, probe }
}

#[test]
fn wasm_and_native_agree_bit_for_bit() {
    let mut w = load();
    for (which, ticks) in [(0u32, 17_200u32), (1, 6_000), (2, 30_000), (3, 20_000)] {
        for seed in [1u64, 42, 7] {
            let wasm = w.run_hash.call(&mut w.store, (seed, which, ticks)).unwrap();
            let native = wasm_check::run_hash(seed, which, ticks);
            assert_eq!(wasm, native, "scenario {which} seed {seed}: wasm {wasm:016x} vs native {native:016x}");
        }
    }
}

#[test]
fn raw_values_agree_too() {
    let mut w = load();
    for which in 0..5u32 {
        let wasm = w.probe.call(&mut w.store, (which, 9_000)).unwrap();
        let native = wasm_check::probe(which, 9_000);
        assert_eq!(wasm.to_bits(), native.to_bits(), "value {which}: wasm {wasm} vs native {native}");
    }
}
