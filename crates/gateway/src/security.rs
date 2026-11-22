//! Link protection state and the attack scenarios from the Phase 1 lab. Whether an attack lands depends on which
//! protections are on; only attacks that land reach the physics (as recorded commands), so replays stay exact.
use serde::Serialize;
use spec_model::Spec;
use twin_core::{Key, Severity};
use twin_sim::{Command, Sim};

#[derive(Debug, Clone, Serialize)]
pub struct LinkState {
    pub id: String,
    pub a: String,
    pub b: String,
    pub phy: String,
    pub protection: String,
    pub on: bool,
    pub verified: u64,
    pub rejected: u64,
}

#[derive(Debug, Clone)]
pub struct Links(pub Vec<LinkState>);

impl Links {
    pub fn new(spec: &Spec) -> Self {
        Links(spec.links.iter().map(|l| LinkState {
            id: l.id(), a: l.a.clone(), b: l.b.clone(), phy: l.phy.clone(), protection: l.sec.clone(), on: true, verified: 0, rejected: 0,
        }).collect())
    }
    pub fn get(&self, id: &str) -> Option<&LinkState> {
        self.0.iter().find(|l| l.id == id)
    }
    pub fn get_mut(&mut self, id: &str) -> Option<&mut LinkState> {
        self.0.iter_mut().find(|l| l.id == id)
    }
    pub fn set(&mut self, sim: &mut Sim, id: &str, on: bool) -> bool {
        match self.get_mut(id) {
            Some(l) => {
                l.on = on;
                sim.twin.event(if on { Severity::Info } else { Severity::Warn }, format!("Protection {} on {id}", if on { "enabled" } else { "DISABLED" }));
                true
            }
            None => false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Attack {
    SpoofTorque,
    ReplayBms,
    DiscoveryFlood,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Outcome {
    pub landed: bool,
    pub blocked_by: Option<String>,
    pub detected: bool,
    pub detail: String,
}

pub fn run(links: &mut Links, sim: &mut Sim, a: Attack) -> Outcome {
    let sens = sim.twin.p.get(Key::HPC_IDS_SENS);
    match a {
        Attack::SpoofTorque => {
            let by = ["gw-zcr", "zcr-mcur"].into_iter().find(|id| links.get(id).is_some_and(|l| l.on));
            if let Some(id) = by {
                links.get_mut(id).unwrap().rejected += 1;
                sim.twin.event(Severity::Warn, format!("MACsec ICV failure on {id} (forged torque request from TCU), dropped"));
                return Outcome { landed: false, blocked_by: Some(id.into()), detected: true, detail: "ICV verification failed, frame discarded".into() };
            }
            let _ = sim.command(Command::AttackSpoofTorque);
            let detected = sens >= 2.0;
            sim.twin.event(if detected { Severity::High } else { Severity::Info }, if detected {
                "Plausibility: 300 Nm rear torque request without pedal input, source TCU".to_string()
            } else {
                "Unprotected torque request accepted. IDS sensitivity too low to flag it".to_string()
            });
            Outcome { landed: true, blocked_by: None, detected, detail: "accepted, no link protection".into() }
        }
        Attack::ReplayBms => {
            if links.get("zcr-bms").is_some_and(|l| l.on) {
                links.get_mut("zcr-bms").unwrap().rejected += 1;
                sim.twin.event(Severity::Warn, "SecOC freshness check failed on zcr–bms (replay), frame dropped");
                return Outcome { landed: false, blocked_by: Some("zcr-bms".into()), detected: true, detail: "SecOC freshness value stale, MAC mismatch".into() };
            }
            let _ = sim.command(Command::AttackReplaySoc);
            let detected = sens >= 3.0;
            sim.twin.event(if detected { Severity::High } else { Severity::Info }, if detected {
                "SOC jumped to 99 %, inconsistent with integrated pack current".to_string()
            } else {
                "Replayed BMS frame accepted. Not detected at this IDS sensitivity".to_string()
            });
            Outcome { landed: true, blocked_by: None, detected, detail: "accepted, no SecOC".into() }
        }
        Attack::DiscoveryFlood => {
            let rate = 5000.0;
            let limit = sim.twin.p.get(Key::GW_RATE_LIMIT);
            if limit < rate {
                if let Some(l) = links.get_mut("gw-tcu") {
                    l.rejected += (rate - limit) as u64;
                }
                sim.twin.event(Severity::Warn, format!("Gateway rate limit: {rate} msg/s SOME/IP-SD from 10.0.0.30, throttled to {limit}"));
                return Outcome { landed: false, blocked_by: Some("gw-tcu".into()), detected: true, detail: "rate limited".into() };
            }
            let _ = sim.command(Command::AttackDiscoveryFlood);
            sim.twin.event(Severity::High, format!("HPC CPU saturated by {rate} msg/s SD flood. GW_RATE_LIMIT ({limit}) is above the attack rate"));
            Outcome { landed: true, blocked_by: None, detected: true, detail: "HPC saturated".into() }
        }
    }
}
