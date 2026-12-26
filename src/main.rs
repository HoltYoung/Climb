#![forbid(unsafe_code)]
mod guard;
mod hardware;
mod lab;
mod policy;
mod search;
mod stats;
mod workload;

use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{env, fs, process::Command};

const DIRECTORY: &str = "/var/lib/climb-lab";
const SERVICE: &str = "climb-lab.service";
const GOALS: [&str; 4] = ["balanced", "performance", "efficiency", "quiet"];
const HELP: &str = "Climb · Linux optimization lab
  climb inspect                 Detect hardware without changing it
  climb benchmark               Run a short local benchmark, no tuning
  climb status [--json]         Current activity, results and settings
  climb start [goal]            Start an authorized overnight session
  climb pause                   Stop, release all settings, keep progress
  climb restore                 Stop and retire this session's experiments
  climb history                 Show recent decisions
  climb simulate                Exercise a full synthetic search in memory
Goals: balanced (default), performance, efficiency, quiet.
The service never starts automatically at boot.";

fn budget(n: usize) -> usize {
    match n {
        0..=4 => 3,
        5..=12 => 2,
        _ => 1,
    }
}
#[cfg(test)]
fn parse<T: serde::de::DeserializeOwned>(v: serde_json::Value) -> Result<T, String> {
    serde_json::from_value(v).map_err(|e| e.to_string())
}
#[derive(Serialize, Deserialize, Debug)]
struct Mode {
    goal: String,
    epoch: u64,
}

fn service_active() -> bool {
    Command::new("/usr/bin/systemctl")
        .args(["is-active", "--quiet", SERVICE])
        .status()
        .is_ok_and(|r| r.success())
}
fn main() -> Result<()> {
    let mut a: Vec<String> = env::args().skip(1).collect();
    let json_mode = a.last().is_some_and(|x| x == "--json");
    if json_mode {
        a.pop();
    }
    let args: Vec<_> = a.iter().map(String::as_str).collect();
    match args.as_slice() {
        [] | ["help" | "--help" | "-h"] => println!("{HELP}"),
        ["--version"] => println!("Climb {}", env!("CARGO_PKG_VERSION")),
        ["inspect"] => println!("{}", serde_json::to_string_pretty(&hardware::inspect())?),
        ["benchmark"] => println!("{}", serde_json::to_string_pretty(&workload::run(false)?)?),
        ["simulate"] => lab::simulate()?,
        ["history"] => lab::history()?,
        ["status"] => {
            let mut v = fs::read_to_string(format!("{DIRECTORY}/status.json"))
                .ok()
                .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
                .unwrap_or(json!({}));
            let active = service_active();
            v["active"] = json!(active);
            v["recovery_pending"] =
                json!(std::path::Path::new("/run/climb/recovery-needed").exists());
            if !active {
                v["held"] = json!({});
                v["failed"] = json!(
                    Command::new("/usr/bin/systemctl")
                        .args(["is-failed", "--quiet", SERVICE])
                        .status()
                        .is_ok_and(|s| s.success())
                );
                v["message"] = if v["failed"] == true {
                    json!("Service failed · see journalctl -u climb-lab")
                } else {
                    json!("Stopped")
                };
            }
            if json_mode {
                println!("{v}");
            } else {
                println!("{}", v["message"].as_str().unwrap_or("Starting…"));
                if v["recovery_pending"] == true {
                    println!("Recovery needed. Run climb restore.");
                }
                if v["tested"].is_number() {
                    println!(
                        "{} tested · {} accepted · {} comparisons",
                        v["tested"], v["accepted"], v["pairs"]
                    );
                }
            }
        }
        ["start"] | ["start", _] | ["pause" | "restore"] => {
            if let ["start", g] = args.as_slice() {
                ensure!(GOALS.contains(g), "Unknown goal");
            }
            let status = Command::new("/usr/bin/pkexec")
                .arg("/usr/libexec/climb-control")
                .args(args)
                .status()?;
            ensure!(
                status.success(),
                "Request cancelled or failed. Check systemctl status {SERVICE}"
            );
        }
        ["guard"] => guard::supervise()?,
        ["recover"] => guard::recover()?,
        ["worker"] => lab::worker()?,
        _ => bail!("{HELP}"),
    }
    Ok(())
}
