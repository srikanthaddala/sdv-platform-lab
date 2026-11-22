//! Virtual ECUs: the real firmware images (Rust, Cortex-M7) run in Renode on emulated STM32H753 boards and talk
//! SecOC-protected CAN-FD. Slow (about 80 s each), so ignored by default:
//!   cargo test -p gateway --test renode_loop -- --ignored --nocapture
//! Needs Renode (set RENODE_DIR, or unpack the portable build under ~/opt/renode) and the thumbv7em target.
use std::path::{Path, PathBuf};
use std::process::Command;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap()
}

fn renode_dir() -> PathBuf {
    if let Ok(d) = std::env::var("RENODE_DIR") {
        return PathBuf::from(d);
    }
    let base = PathBuf::from(std::env::var("HOME").unwrap()).join("opt/renode");
    std::fs::read_dir(&base)
        .unwrap_or_else(|_| panic!("no Renode under {}; set RENODE_DIR", base.display()))
        .filter_map(|e| e.ok().map(|e| e.path()))
        .find(|p| p.join("renode").exists())
        .expect("a renode portable directory")
}

fn build_firmware(features: Option<&str>, target_dir: &str) -> PathBuf {
    let fw = root().join("hil/firmware");
    let mut c = Command::new(env!("CARGO"));
    c.current_dir(&fw).args(["build", "--release", "--target-dir", target_dir]);
    if let Some(f) = features {
        c.args(["--features", f]);
    }
    let out = c.output().expect("cargo runs");
    assert!(out.status.success(), "firmware build failed:\n{}", String::from_utf8_lossy(&out.stderr));
    fw.join(target_dir).join("thumbv7em-none-eabihf/release")
}

/// Run both images on one CAN hub for `secs` of virtual time. Returns (bms log, plant log).
fn run_renode(bms_elf: &Path, plant_elf: &Path, secs: u32, tag: &str) -> (String, String) {
    let rd = renode_dir();
    let dir = std::env::temp_dir().join(format!("sdv-renode-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let script = format!(
        r#"using sysbus
emulation CreateCANHub "canHub"
logLevel 3

mach create "bms"
machine LoadPlatformDescription @{rd}/platforms/boards/nucleo_h753zi.repl
sysbus SetHookAfterPeripheralRead syscfg "if offset == 0x20: value = value | 0x100"
connector Connect sysbus.fdcan1 canHub
sysbus.usart3 CreateFileBackend @{dir}/bms.log true
sysbus LoadELF @{bms}

mach create "plant"
machine LoadPlatformDescription @{rd}/platforms/boards/nucleo_h753zi.repl
sysbus SetHookAfterPeripheralRead syscfg "if offset == 0x20: value = value | 0x100"
connector Connect sysbus.fdcan1 canHub
sysbus.usart3 CreateFileBackend @{dir}/plant.log true
sysbus LoadELF @{plant}

emulation SetGlobalQuantum "0.0005"
emulation RunFor "{secs}"
quit
"#,
        rd = rd.display(),
        dir = dir.display(),
        bms = bms_elf.display(),
        plant = plant_elf.display(),
    );
    // NOTE: the SYSCFG hook stands in for the I/O compensation cell READY bit, which Renode's H7 model lacks.
    std::fs::write(dir.join("run.resc"), script).unwrap();
    let out = Command::new("timeout")
        .arg("300")
        .arg(rd.join("renode"))
        .args(["--disable-xwt", "--plain", "--console"])
        .arg(dir.join("run.resc"))
        .output()
        .expect("renode runs");
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("Renode is quitting"), "renode did not finish: {}", &text[text.len().saturating_sub(800)..]);
    let read = |n: &str| std::fs::read_to_string(dir.join(n)).unwrap_or_default();
    (read("bms.log"), read("plant.log"))
}

#[derive(Debug)]
struct Lim {
    tick: u32,
    temp: f32,
    dis: f32,
    chg: f32,
    derate: f32,
    accepted: u32,
    rejected: u32,
}

fn parse_lims(log: &str) -> Vec<Lim> {
    log.lines()
        .filter(|l| l.starts_with("LIM "))
        .map(|l| {
            let f = |k: &str| l.split_whitespace().find_map(|w| w.strip_prefix(&format!("{k}="))).unwrap().parse::<f32>().unwrap();
            Lim { tick: f("tick") as u32, temp: f("temp"), dis: f("dis"), chg: f("chg"), derate: f("derate"), accepted: f("accepted") as u32, rejected: f("rejected") as u32 }
        })
        .collect()
}

#[test]
#[ignore = "needs Renode; takes about 80 s"]
fn the_virtual_bms_ecu_derates_with_temperature_over_authenticated_can_fd() {
    let rel = build_firmware(None, "target");
    let (bms, plant) = run_renode(&rel.join("bms"), &rel.join("plant_stub"), 11, "ok");
    println!("{bms}\n{plant}");
    assert!(bms.contains("BMS ready") && plant.contains("PLANT ready"), "both images boot");
    let lims = parse_lims(&plant);
    assert!(lims.len() >= 18, "{} LIM lines", lims.len());
    let last = lims.last().unwrap();
    assert!(last.accepted >= 940 && last.rejected == 0, "the plant should get an authenticated answer to nearly every frame: {last:?}");
    assert!(plant.contains("PLANT done accepted=1000 rejected=0"), "all 1000 answers accepted");
    let at = |t: f32| lims.iter().find(|l| (l.temp - t).abs() < 0.3).unwrap_or_else(|| panic!("no sample near {t} C"));
    let cool = at(30.0);
    assert_eq!((cool.dis, cool.chg, cool.derate), (600.0, 250.0, 1.0), "full limits when cool");
    let warm = at(50.0);
    assert!((warm.dis - 300.0).abs() < 1.0 && (warm.chg - 125.0).abs() < 1.0 && (warm.derate - 0.5).abs() < 0.01, "half at 50 C (5 K into the 10 K derate band): {warm:?}");
    let hot = at(60.0);
    assert_eq!((hot.dis, hot.chg), (0.0, 0.0), "no current at 60 C");
    // the limits only ever fall as the plant heats up
    assert!(lims.windows(2).all(|w| w[1].dis <= w[0].dis + 0.01), "derating is monotonic");
    assert!(lims.iter().any(|l| l.tick > 0 && l.dis > 0.0 && l.dis < 600.0), "and it passes through intermediate values");
}

#[test]
#[ignore = "needs Renode; takes about 30 s"]
fn the_ecu_refuses_frames_signed_with_the_wrong_key() {
    let good = build_firmware(None, "target");
    let bad = build_firmware(Some("bad-key"), "target-badkey");
    let (bms, plant) = run_renode(&good.join("bms"), &bad.join("plant_stub"), 3, "badkey");
    println!("{bms}\n{plant}");
    assert!(bms.contains("BMS rejected plant frame"), "the ECU must log the rejection: {bms}");
    let lims = parse_lims(&plant);
    assert!(!lims.is_empty());
    assert!(lims.iter().all(|l| l.accepted == 0), "an ECU that rejects the plant never answers it: {lims:?}");
}
