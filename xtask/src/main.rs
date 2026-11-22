use spec_model::Spec;
use std::{
    env, fs,
    path::PathBuf,
    process::{Command, ExitCode},
};

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
    let spec = match Spec::load(root.join("spec/platform.yaml")) {
        Ok(s) => s,
        Err(e) => return fail(&e),
    };
    match args.first().map(String::as_str) {
        Some("check") => match spec.validate() {
            Ok(()) => {
                println!(
                    "spec/platform.yaml ok: {} components, {} links, {} parameters, {} signals, {} CAN messages, {} DIDs",
                    spec.components.len(),
                    spec.links.len(),
                    spec.parameters.len(),
                    spec.signals.len(),
                    spec.can_messages.len(),
                    spec.dids.len()
                );
                ExitCode::SUCCESS
            }
            Err(errs) => fail(&errs.join("\n")),
        },
        Some("gen") => {
            if let Err(errs) = spec.validate() {
                return fail(&errs.join("\n"));
            }
            let out = args.get(1).map(PathBuf::from).unwrap_or_else(|| root.join("generated"));
            fs::create_dir_all(&out).unwrap();
            for (name, body) in xtask::generated_files(&spec) {
                fs::write(out.join(name), body).unwrap();
                println!("wrote {}", out.join(name).display());
            }
            ExitCode::SUCCESS
        }
        Some("web") => web(&spec, &root),
        Some("certs") => {
            let dir = args.get(1).map(PathBuf::from).unwrap_or_else(|| root.join("generated/certs"));
            match pki::generate(&["tester", "gateway", "backend"]).map_err(|e| e.to_string()).and_then(|p| p.write(&dir).map_err(|e| e.to_string())) {
                Ok(()) => {
                    println!("test PKI in {}: ca.pem, server.pem/.key, tester, gateway, backend client certificates (NOT for production)", dir.display());
                    ExitCode::SUCCESS
                }
                Err(e) => fail(&e),
            }
        }
        _ => fail("usage: cargo run -p xtask -- <check | gen [out-dir] | web | certs [out-dir]>"),
    }
}

/// Build the wasm twin and its JavaScript bindings into web/pkg.
fn web(spec: &Spec, root: &std::path::Path) -> ExitCode {
    let cargo = env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let built = Command::new(&cargo)
        .current_dir(root)
        .args(["build", "--release", "--target", "wasm32-unknown-unknown", "-p", "sdv-wasm"])
        .status();
    if !matches!(built, Ok(s) if s.success()) {
        return fail("wasm build failed (rustup target add wasm32-unknown-unknown)");
    }
    let out = root.join("web/pkg");
    let bound = Command::new("wasm-bindgen")
        .current_dir(root)
        .args(["--target", "web", "--no-typescript", "--out-dir"])
        .arg(&out)
        .arg("target/wasm32-unknown-unknown/release/sdv_wasm.wasm")
        .status();
    if !matches!(bound, Ok(s) if s.success()) {
        return fail("wasm-bindgen failed; install it with: cargo install wasm-bindgen-cli --version 0.2.130");
    }
    if let Err(e) = xtask::copy_platform_json(spec, &root.join("web")) {
        return fail(&e);
    }
    let gen_dir = root.join("web/generated");
    fs::create_dir_all(&gen_dir).unwrap();
    for (name, body) in xtask::generated_files(spec) {
        fs::write(gen_dir.join(name), body).unwrap();
    }
    println!("web client ready: serve ./web (or run sdv-gateway --web web)");
    ExitCode::SUCCESS
}

fn fail(msg: &str) -> ExitCode {
    eprintln!("{msg}");
    ExitCode::FAILURE
}
