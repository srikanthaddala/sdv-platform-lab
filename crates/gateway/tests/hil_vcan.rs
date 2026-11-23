//! The complete hardware-in-the-loop path: twin (gateway) <-> vcan0 <-> Renode <-> BMS firmware.
//! Verified 2026-11-23 on vcan0. It needs a vcan0 interface, which needs root once:
//!   sudo modprobe vcan && sudo ip link add dev vcan0 type vcan && sudo ip link set up vcan0
//! then: cargo test -p gateway --test hil_vcan -- --ignored --nocapture
use gateway::can::{SocketCanBus, SocketCanRx};
use gateway::hub::Hub;
use gateway::net;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::Duration;
use twin_sim::Command as Cmd;

struct Renode(Child);
// Renode's console quits on stdin EOF, so the child gets a pipe that stays open until Drop.

impl Drop for Renode {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap()
}

fn start_ecu() -> (Renode, PathBuf) {
    let fw = root().join("hil/firmware");
    let st = Command::new(env!("CARGO")).current_dir(&fw).args(["build", "--release"]).status().unwrap();
    assert!(st.success(), "firmware build");
    let rd = std::env::var("RENODE_DIR").map(PathBuf::from).unwrap_or_else(|_| {
        let base = PathBuf::from(std::env::var("HOME").unwrap()).join("opt/renode");
        std::fs::read_dir(base).unwrap().filter_map(|e| e.ok().map(|e| e.path())).find(|p| p.join("renode").exists()).expect("renode")
    });
    let dir = std::env::temp_dir().join(format!("sdv-hil-vcan-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let log = dir.join("bms.log");
    let script = std::fs::read_to_string(root().join("hil/renode/bms-vcan.resc"))
        .unwrap()
        .replace("RENODE_DIR", &rd.display().to_string())
        .replace("LOG_FILE", &log.display().to_string())
        .replace("BMS_ELF", &fw.join("target/thumbv7em-none-eabihf/release/bms").display().to_string());
    std::fs::write(dir.join("run.resc"), script).unwrap();
    let child = Command::new(rd.join("renode"))
        .args(["--disable-xwt", "--plain", "--console"])
        .arg(dir.join("run.resc"))
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("renode starts");
    (Renode(child), log)
}

#[test]
#[ignore = "needs vcan0 (root, once) and Renode"]
fn the_twin_runs_on_current_limits_commanded_by_firmware_over_vcan() {
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(4).enable_all().build().unwrap();
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| rt.block_on(body())));
    // The CAN rx task blocks in a socket read; do not wait for it (a normal runtime drop would hang here).
    rt.shutdown_background();
    if let Err(e) = r {
        std::panic::resume_unwind(e);
    }
}

async fn body() {
    let (_ecu, log) = start_ecu();
    tokio::time::sleep(Duration::from_secs(8)).await; // let the firmware boot
    let hub = Hub::new(1, 1.0);
    hub.command(Cmd::Param { name: "TMS_PUMP_DUTY".into(), value: 10.0 }).unwrap();
    let bus = SocketCanBus::open("vcan0").expect("vcan0 exists");
    let rx = SocketCanRx::open("vcan0").unwrap();
    tokio::spawn({ let h = hub.clone(); async move { h.run().await } });
    tokio::spawn(net::run_can_tx(hub.clone(), Box::new(bus)));
    tokio::spawn(net::run_can_rx(hub.clone(), Box::new(rx)));

    // The firmware answers: external limits appear on the twin.
    let mut seen = false;
    for _ in 0..200 {
        tokio::time::sleep(Duration::from_millis(250)).await;
        if hub.lock().sim.twin.s.bms_ext.is_some() {
            seen = true;
            break;
        }
    }
    assert!(seen, "no BmsLimits from the firmware; its log:\n{}", std::fs::read_to_string(&log).unwrap_or_default());
    let e = hub.lock().sim.twin.s.bms_ext.unwrap();
    assert!((e.i_dis_max_a - 600.0).abs() < 1.0, "calibration reached the ECU and came back: {e:?}");

    // Calibration written on the twin (as an XCP download would) is carried to the ECU and changes the limit.
    hub.command(Cmd::Param { name: "BMS_I_DIS_MAX".into(), value: 300.0 }).unwrap();
    let mut halved = false;
    for _ in 0..120 {
        tokio::time::sleep(Duration::from_millis(250)).await;
        if (hub.lock().sim.twin.s.bms_ext.unwrap().i_dis_max_a - 300.0).abs() < 1.0 {
            halved = true;
            break;
        }
    }
    assert!(halved, "the ECU never applied the new calibration");
    // A hot pack makes the firmware derate, and the vehicle follows.
    hub.command(Cmd::Fault { key: "cell_hot".into(), on: true }).unwrap();
    let mut derated = false;
    for n in 0..1200 {
        tokio::time::sleep(Duration::from_millis(500)).await;
        let g = hub.lock();
        if n % 40 == 0 {
            println!("t={}s t_cell={:.1} i_dis_max={:.0}", n / 2, g.sim.twin.s.t_cell, g.sim.twin.s.bms_ext.unwrap().i_dis_max_a);
        }
        if g.sim.twin.s.bms_ext.unwrap().i_dis_max_a < 100.0 && g.sim.twin.s.t_cell > 46.0 {
            derated = true;
            break;
        }
    }
    assert!(derated, "the firmware should shut the pack down as it overheats");
    println!("{}", std::fs::read_to_string(&log).unwrap_or_default());
}
