//! Polkit entry point. No shell, variable paths or arbitrary units.
#![forbid(unsafe_code)]
use anyhow::{Result, bail, ensure};
use serde_json::json;
use std::{env, fs, path::Path, process::Command};
const MODE: &str = "/var/lib/climb-guard/mode.json";
fn run(tool: &str, args: &[&str]) -> Result<()> {
    ensure!(
        Command::new(tool)
            .env_clear()
            .args(args)
            .status()?
            .success(),
        "Command failed: {tool}"
    );
    Ok(())
}
fn service(verb: &str) -> Result<()> {
    run("/usr/bin/systemctl", &[verb, "climb-lab.service"])
}
fn main() -> Result<()> {
    let args: Vec<String> = env::args().skip(1).collect();
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    let goal = match args.as_slice() {
        ["start"] => "balanced",
        [
            "start",
            g @ ("balanced" | "performance" | "efficiency" | "quiet"),
        ] => g,
        ["pause" | "restore"] => "balanced",
        _ => bail!("Invalid Climb action"),
    };
    let lock = fs::File::open("/var/lib/climb-guard")?;
    lock.try_lock()?;
    let mut epoch = if Path::new(MODE).try_exists()? {
        serde_json::from_slice::<serde_json::Value>(&fs::read(MODE)?)?["epoch"]
            .as_u64()
            .unwrap_or(0)
    } else {
        0
    };
    service("stop")?;
    run("/usr/bin/climb", &["recover"])?;
    if args[0] == "pause" {
        return Ok(());
    }
    if args[0] == "restore" {
        epoch += 1;
    }
    let tmp = "/var/lib/climb-guard/mode.new";
    fs::write(
        tmp,
        serde_json::to_vec(&json!({"epoch":epoch,"goal":goal}))?,
    )?;
    fs::rename(tmp, MODE)?;
    if args[0] == "start" {
        service("start")?;
    }
    Ok(())
}
