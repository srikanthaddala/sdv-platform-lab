use std::{env, fs, io::Write, process::ExitCode, time::Instant};
use twin_sim::{replay, Recording, Scenario};

fn usage() -> ExitCode {
    eprintln!("usage:
  twin-sim list
  twin-sim run <scenario|file.json> [--seed N] [--dt S] [--every TICKS] [--csv out.csv] [--record rec.json]
  twin-sim replay rec.json
  twin-sim bench [seconds]");
    ExitCode::from(2)
}

fn flag(args: &[String], name: &str) -> Option<String> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned()
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("list") => {
            for n in Scenario::builtin_names() {
                let s = Scenario::builtin(n).unwrap();
                println!("{:16} {:>6.0} s  {}", s.name, s.seconds, s.description);
            }
            ExitCode::SUCCESS
        }
        Some("run") => {
            let Some(which) = args.get(1) else { return usage() };
            let scen = match Scenario::builtin(which) {
                Some(s) => s,
                None => match fs::read_to_string(which).ok().and_then(|t| serde_json::from_str(&t).ok()) {
                    Some(s) => s,
                    None => {
                        eprintln!("unknown scenario {which}");
                        return ExitCode::FAILURE;
                    }
                },
            };
            let seed = flag(&args, "--seed").and_then(|s| s.parse().ok()).unwrap_or(1);
            let dt = flag(&args, "--dt").and_then(|s| s.parse().ok()).unwrap_or(0.02);
            let every = flag(&args, "--every").and_then(|s| s.parse().ok()).unwrap_or(50);
            let mut csv = flag(&args, "--csv").map(|p| fs::File::create(p).expect("csv file"));
            if let Some(f) = csv.as_mut() {
                writeln!(f, "t,speed_kmh,soc_pct,pack_kw,pack_a,cell_c,inv_f_c,inv_r_c,coolant_c,torque_f,torque_r,regen_kw,limiter,dtcs").unwrap();
            }
            let t0 = Instant::now();
            let rec = scen
                .run(seed, dt, every, |sim| {
                    if let Some(f) = csv.as_mut() {
                        let s = &sim.twin.s;
                        let dtcs: Vec<&str> = sim.twin.dtcs.iter().filter(|d| d.active).map(|d| d.code.as_str()).collect();
                        writeln!(f, "{:.2},{:.2},{:.3},{:.2},{:.1},{:.2},{:.2},{:.2},{:.2},{:.1},{:.1},{:.2},{},{}", sim.time(), s.v * 3.6,
                            s.soc * 100.0, s.p, s.i, s.t_cell, s.t_inv_f, s.t_inv_r, s.t_cool, s.t_f, s.t_r, s.regen,
                            s.limiter.as_str(), dtcs.join("|")).unwrap();
                    }
                })
                .expect("scenario commands are valid");
            let el = t0.elapsed().as_secs_f64();
            println!("{}: {:.0} s simulated in {:.3} s ({:.0}x real time), {} ticks, final hash {:016x}",
                scen.name, scen.seconds, el, scen.seconds / el.max(1e-9), rec.ticks, rec.final_hash);
            if let Some(p) = flag(&args, "--record") {
                fs::write(&p, serde_json::to_string_pretty(&rec).unwrap()).unwrap();
                println!("recorded to {p}");
            }
            ExitCode::SUCCESS
        }
        Some("replay") => {
            let Some(p) = args.get(1) else { return usage() };
            let rec: Recording = serde_json::from_str(&fs::read_to_string(p).expect("recording file")).expect("valid recording");
            match replay(&rec) {
                Ok(h) if h == rec.final_hash => {
                    println!("replay is bit-exact: {h:016x} after {} ticks", rec.ticks);
                    ExitCode::SUCCESS
                }
                Ok(h) => {
                    eprintln!("REPLAY DIVERGED: recorded {:016x}, replayed {h:016x}", rec.final_hash);
                    ExitCode::FAILURE
                }
                Err(e) => {
                    eprintln!("recording contains an invalid command: {e:?}");
                    ExitCode::FAILURE
                }
            }
        }
        Some("bench") => {
            let secs: f64 = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(36000.0);
            let mut sim = twin_sim::Sim::new(1, 0.02);
            let n = (secs / 0.02) as u64;
            let t0 = Instant::now();
            sim.run_ticks(n);
            let el = t0.elapsed().as_secs_f64();
            println!("{secs:.0} s simulated in {el:.3} s: {:.2} M steps/s, {:.0}x real time (hash {:016x})",
                n as f64 / el / 1e6, secs / el, sim.twin.state_hash());
            ExitCode::SUCCESS
        }
        _ => usage(),
    }
}
