use crate::{
    DIRECTORY, Mode,
    guard::{self, Reply, Request},
    hardware::{self as hw, Knobs, Settings},
    search::{self, Study},
    stats::BLOCKS,
    workload::{self, Sample},
};
use anyhow::{Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    io::{self, Write},
    path::Path,
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const CALIBRATION: usize = 6;
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
fn rpc(req: Request) -> Result<Reply> {
    println!("{}", serde_json::to_string(&req)?);
    io::stdout().flush()?;
    let mut s = String::new();
    ensure!(io::stdin().read_line(&mut s)? > 0, "Guard unavailable");
    Ok(serde_json::from_str(&s)?)
}
fn key(mode: &Mode, r: &Reply) -> Result<String> {
    let identity = json!([
        env!("CARGO_PKG_VERSION"),
        mode,
        hw::read("/proc/sys/kernel/osrelease"),
        hw::read("/sys/devices/system/cpu/online"),
        hw::read("/sys/devices/system/cpu/cpufreq/policy0/scaling_driver"),
        hw::read("/sys/devices/system/cpu/cpufreq/policy0/scaling_governor"),
        hw::read("/sys/devices/system/cpu/cpu0/microcode/version"),
        hw::read("/sys/class/dmi/id/bios_version"),
        hw::read("/sys/devices/system/cpu/intel_pstate/no_turbo"),
        hw::read("/sys/devices/system/cpu/intel_pstate/max_perf_pct"),
        r.profile,
        r.knobs,
        r.energy.is_some() && r.range.is_some()
    ]);
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&identity)?)
    ))
}
fn schema(db: &Connection) -> Result<()> {
    db.execute_batch("PRAGMA synchronous=FULL;
        CREATE TABLE IF NOT EXISTS studies(id TEXT PRIMARY KEY, state TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS evidence(study TEXT, stamp INTEGER, stage TEXT, settings TEXT, data TEXT);
        CREATE TABLE IF NOT EXISTS decisions(study TEXT, stamp INTEGER, data TEXT);")?;
    Ok(())
}
fn save(db: &Connection, k: &str, s: &Study) -> Result<()> {
    db.execute(
        "INSERT OR REPLACE INTO studies VALUES (?1,?2)",
        params![k, serde_json::to_string(s)?],
    )?;
    Ok(())
}
fn load(db: &Connection, k: &str, mode: &Mode, r: &Reply) -> Result<Study> {
    let saved: Option<String> = db
        .query_row("SELECT state FROM studies WHERE id=?1", [k], |r| r.get(0))
        .optional()?;
    if let Some(s) = saved {
        return Ok(serde_json::from_str(&s)?);
    }
    Ok(Study::new(
        r.knobs.clone(),
        &mode.goal,
        r.energy.is_some() && r.range.is_some(),
    ))
}
pub fn history() -> Result<()> {
    let path = Path::new(DIRECTORY).join("results.sqlite");
    if !path.exists() {
        println!("No completed trials.");
        return Ok(());
    }
    let db = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let mut stmt = db.prepare("SELECT data FROM decisions ORDER BY rowid DESC LIMIT 30")?;
    for row in stmt.query_map([], |r| r.get::<_, String>(0))? {
        println!("{}", row?)
    }
    Ok(())
}
fn report(s: &Study, words: &str, held: &Settings) -> Result<()> {
    let view = json!({"goal":s.goal,"message":words,"time":now(),"meter":s.meter,
        "accepted":s.results.iter().filter(|r|r.kept).count(),"best":s.best,"held":held,"pairs":s.pairs,
        "generation":s.pairs/12,"tested":s.results.len(),"total":s.total(),"current":s.current,"stage":s.stage,
        "blocks":s.blocks.len(),"target":BLOCKS,"calibration":s.baseline.len(),"baseline_target":CALIBRATION,
        "recent":s.results.iter().rev().take(12).collect::<Vec<_>>()});
    guard::atomic(
        &Path::new(DIRECTORY).join("status.json"),
        &serde_json::to_vec(&view)?,
    )
}
fn measure(plan: &Settings, holdout: bool, meter: bool) -> Result<Option<Sample>> {
    let start = rpc(Request::Begin(plan.clone()))?;
    if !start.wait.is_empty() {
        return Ok(None);
    }
    let measurement = workload::run(holdout);
    let end = rpc(Request::End)?;
    if !end.wait.is_empty() {
        return Ok(None);
    }
    let mut sample = measurement?;
    sample.temperature_c = end.temp;
    sample.package_j = workload::energy(start.energy, end.energy, start.range);
    if meter && sample.package_j.is_none() {
        return Ok(None);
    }
    Ok(Some(sample))
}
fn step(db: &mut Connection, id: &str, s: &mut Study) -> Result<bool> {
    let stock = Settings::new();
    if s.baseline.len() < CALIBRATION {
        report(s, "Measuring your starting performance", &stock)?;
        let Some(x) = measure(&stock, false, s.meter)? else {
            return Ok(false);
        };
        s.baseline.push(x);
        save(db, id, s)?;
        return Ok(true);
    }
    if !s.select()? {
        s.completed = Some(now());
        save(db, id, s)?;
        return Ok(true);
    }
    let i = s.blocks.len();
    let holdout = s.stage == "Confirmation";
    let plan = s.current.as_ref().unwrap();
    let name = if holdout {
        "Confirming with database and sorting tasks"
    } else {
        "Testing compression and parallel hashing"
    };
    report(s, &format!("{name} · block {} of {BLOCKS}", i + 1), &stock)?;
    let mut samples = vec![];
    for pos in 0..4 {
        let changed = (pos == 1 || pos == 2) ^ (i % 2 == 1);
        let Some(x) = measure(if changed { plan } else { &stock }, holdout, s.meter)? else {
            return Ok(false);
        };
        samples.push(x);
    }
    let tx = db.transaction()?;
    tx.execute(
        "INSERT INTO evidence VALUES(?1,?2,?3,?4,?5)",
        params![
            id,
            now() as i64,
            &s.stage,
            serde_json::to_string(plan)?,
            serde_json::to_string(&samples)?
        ],
    )?;
    s.blocks.push(samples.try_into().unwrap());
    if s.blocks.len() == BLOCKS
        && let Some(row) = s.evaluate(now())?
    {
        tx.execute(
            "INSERT INTO decisions VALUES(?1,?2,?3)",
            params![id, row.at as i64, serde_json::to_string(&row)?],
        )?;
    }
    save(&tx, id, s)?;
    tx.commit()?;
    Ok(true)
}

pub fn worker() -> Result<()> {
    let mode: Mode = serde_json::from_str(&std::env::var("CLIMB_MODE")?)?;
    let mut db = Connection::open("results.sqlite")?;
    schema(&db)?;
    let mut id = String::new();
    let mut s = Study::new(Knobs::new(), &mode.goal, false);
    loop {
        let reply = rpc(Request::State)?;
        if !hw::ac() || reply.wait == "Connect the charger" {
            report(
                &s,
                "Connect the charger to begin or resume",
                &Settings::new(),
            )?;
            thread::sleep(Duration::from_secs(5));
            continue;
        }
        let k = key(&mode, &reply)?;
        if id != k {
            if !reply.held.is_empty() {
                rpc(Request::Release)?;
                continue;
            }
            id = k;
            s = load(&db, &id, &mode, &reply)?;
            s.refresh_if_due(now());
            save(&db, &id, &s)?;
        } else if s.refresh_if_due(now()) {
            rpc(Request::Release)?;
            save(&db, &id, &s)?;
            continue;
        }
        let reason = if s.knobs.is_empty() {
            "No compatible CPU controls · observation only"
        } else if !s.meter && matches!(s.goal.as_str(), "quiet" | "efficiency") {
            "Package energy unavailable · choose performance or balanced"
        } else if s.completed.is_some() {
            "All supported plans measured · weekly retest scheduled"
        } else {
            &reply.wait
        };
        if !reason.is_empty() {
            let mut held = reply.held;
            if !s.best.is_empty()
                && s.results.iter().any(|r| {
                    r.change == s.best && r.kept && r.stage == "Confirmation" && r.verdict.pass
                })
                && held.is_empty()
                && (s.completed.is_some() || reason.contains("desktop"))
            {
                held = rpc(Request::Hold(s.best.clone()))?.held;
            }
            report(&s, reason, &held)?;
            thread::sleep(Duration::from_secs(6));
            continue;
        }
        if !reply.held.is_empty() {
            rpc(Request::Release)?;
        }
        if !step(&mut db, &id, &mut s)? {
            report(
                &s,
                "Interrupted · partial block discarded",
                &Settings::new(),
            )?;
            thread::sleep(Duration::from_secs(5));
        } else {
            thread::sleep(Duration::from_secs(2));
        }
    }
}
pub fn simulate() -> Result<()> {
    let knobs: Knobs = (0..3)
        .map(|i| {
            (
                format!("Simulated group {i}"),
                hw::Knob {
                    original: "power".into(),
                    label: "simulated".into(),
                    choices: vec![
                        "performance".into(),
                        "balance_performance".into(),
                        "balance_power".into(),
                    ],
                    files: vec![format!("sim-{i}").into()],
                },
            )
        })
        .collect();
    let mut s = Study::new(knobs, "balanced", true);
    let db = Connection::open_in_memory()?;
    schema(&db)?;
    while s.select()? {
        let pass = s.results.len().is_multiple_of(3);
        s.blocks = search::fixture(if pass { 94. } else { 103. }, if pass { 92. } else { 110. });
        let _ = s.evaluate(now())?;
        save(&db, "sim", &s)?;
        s = load(
            &db,
            "sim",
            &Mode {
                goal: "balanced".into(),
                epoch: 0,
            },
            &Reply::default(),
        )?;
    }
    ensure!(
        s.results.len() == s.total() && !s.best.is_empty(),
        "Incomplete simulated search"
    );
    println!(
        "Synthetic only: {} plans, {} paired strategy comparisons. No system settings changed.",
        s.results.len(),
        s.pairs
    );
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn full_replay() {
        simulate().unwrap()
    }
    #[test]
    fn goal_resets_baseline() {
        let mut mode = Mode {
            goal: "balanced".into(),
            epoch: 0,
        };
        let r = Reply::default();
        let k = key(&mode, &r).unwrap();
        mode.epoch = 1;
        assert_ne!(key(&mode, &r).unwrap(), k);
    }
}
