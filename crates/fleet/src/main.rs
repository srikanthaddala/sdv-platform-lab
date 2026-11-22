use fleet::detect::*;
use fleet::{csv_rows, fingerprint, generate, Config, Label, CSV_HEADER};
use std::{env, fs, io::Write, process::ExitCode, time::Instant};

fn arg<T: std::str::FromStr>(a: &[String], n: &str, d: T) -> T {
    a.iter().position(|x| x == n).and_then(|i| a.get(i + 1)).and_then(|v| v.parse().ok()).unwrap_or(d)
}

fn main() -> ExitCode {
    let a: Vec<String> = env::args().skip(1).collect();
    let cfg = Config {
        episodes: arg(&a, "--episodes", 1000),
        base_seed: arg(&a, "--seed", 1),
        seconds: arg(&a, "--seconds", 120.0),
        every: arg(&a, "--every", 25),
        normal_fraction: arg(&a, "--normal", 0.5),
    };
    match a.first().map(String::as_str) {
        Some("generate") => {
            let t0 = Instant::now();
            let eps = generate(&cfg);
            let el = t0.elapsed().as_secs_f64();
            let n: usize = eps.iter().map(|e| e.samples.len()).sum();
            let steps = cfg.episodes as f64 * cfg.seconds / 0.02;
            eprintln!("{} episodes, {} samples in {:.2} s: {:.0} episodes/s, {:.1} M twin steps/s, fingerprint {:016x}",
                eps.len(), n, el, eps.len() as f64 / el, steps / el / 1e6, fingerprint(&eps));
            if let Some(i) = a.iter().position(|x| x == "--out") {
                let mut f = fs::File::create(&a[i + 1]).expect("output file");
                writeln!(f, "{CSV_HEADER}").unwrap();
                for e in &eps {
                    f.write_all(csv_rows(e).as_bytes()).unwrap();
                }
                eprintln!("wrote {}", a[i + 1]);
            }
            ExitCode::SUCCESS
        }
        Some("score") => {
            let eps = generate(&cfg);
            println!("{} episodes ({} s each, seed {})", eps.len(), cfg.seconds, cfg.base_seed);
            let mut dets: Vec<Box<dyn Detector>> = vec![Box::new(SocConsistency), Box::new(TorqueWithoutPedal), Box::new(ThermalResidual::default()), Box::new(DtcWatcher)];
            for d in dets.iter_mut() {
                let r = evaluate(d.as_mut(), &eps);
                println!("\n{}: precision {:.3}, recall {:.3} (samples)", d.name(), r.overall.precision(), r.overall.recall());
                for l in Label::ALL.iter().filter(|l| **l != Label::Normal) {
                    if let Some((hit, n)) = r.detected_episodes.get(l) {
                        println!("  {:22} detected in {:>4}/{:<4} episodes", l.name(), hit, n);
                    }
                }
                let (fa, n) = r.false_alarm_episodes.values().fold((0, 0), |(a, b), (x, y)| (a + x, b + y));
                println!("  false alarms (outside the anomaly window): {fa}/{n} episodes");
            }
            ExitCode::SUCCESS
        }
        _ => {
            eprintln!("usage: sdv-fleet generate [--episodes N --seed S --seconds T --every K --normal F --out data.csv]\n       sdv-fleet score    [same options]");
            ExitCode::from(2)
        }
    }
}
