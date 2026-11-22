use spec_model::Spec;
use std::{env, fs, path::PathBuf, process::ExitCode};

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
                println!("spec/platform.yaml ok: {} components, {} links, {} parameters, {} signals, {} CAN messages, {} DIDs",
                    spec.components.len(), spec.links.len(), spec.parameters.len(), spec.signals.len(), spec.can_messages.len(), spec.dids.len());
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
            let files = [
                ("platform.a2l", xtask::a2l(&spec)),
                ("platform.dbc", xtask::dbc(&spec)),
                ("vss.json", serde_json::to_string_pretty(&xtask::vss_json(&spec)).unwrap()),
                ("platform.json", serde_json::to_string_pretty(&xtask::spec_json(&spec)).unwrap()),
            ];
            for (name, body) in files {
                fs::write(out.join(name), body).unwrap();
                println!("wrote {}", out.join(name).display());
            }
            ExitCode::SUCCESS
        }
        _ => fail("usage: cargo run -p xtask -- <check | gen [out-dir]>"),
    }
}

fn fail(msg: &str) -> ExitCode {
    eprintln!("{msg}");
    ExitCode::FAILURE
}
