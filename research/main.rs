#![forbid(unsafe_code)]
mod evidence;
mod machine;
#[path = "../src/policy.rs"]
#[allow(dead_code)]
mod policy;
mod search;

use anyhow::{Context, Result, bail, ensure};
use evidence::{Boot, Task, evaluate};
use rusqlite::{Connection, OpenFlags, params};
use search::History;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

fn hash(data: impl AsRef<[u8]>) -> String {
    format!("{:x}", Sha256::digest(data))
}

fn manifest(root: &Path) -> Result<String> {
    let mut sums = String::new();
    for file in [
        "Image",
        "guest.config",
        "good.cpio",
        "bad.cpio",
        "QEMU_EFI.fd",
        "probe.fat",
        "control.fat",
        machine::QEMU,
    ] {
        let path = root.join("inputs").join(file);
        let meta = fs::symlink_metadata(&path).with_context(|| format!("missing {file}"))?;
        ensure!(
            meta.is_file() && meta.len() <= 128 * 1024 * 1024,
            "invalid artifact {file}"
        );
        sums.push_str(&format!("{}  {file}\n", hash(fs::read(path)?)));
    }
    ensure!(
        sums == fs::read_to_string(root.join("SHA256SUMS"))?,
        "inputs changed; review and verify again"
    );
    Ok(sums)
}
fn checks() -> Vec<Boot> {
    use Task::*;
    [
        (Firmware, 4, 0),
        (Control, 4, 0),
        (Firmware, 4, 0),
        (Missing, 0, 0),
        (Failing, 4, 0),
        (Kernel, 4, 2),
        (Kernel, 0, 2),
        (Kernel, 4, 91),
        (Kernel, 0, 91),
        (Kernel, 4, 187),
        (Kernel, 0, 187),
    ]
    .map(|(task, cpu, plan)| Boot {
        task,
        cpu,
        plan,
        seed: 23,
    })
    .to_vec()
}

#[derive(Serialize, Deserialize)]
struct Trace {
    job: Boot,
    args: Vec<String>,
    serial: String,
}
#[derive(Serialize, Deserialize)]
struct Batch {
    at: u64,
    verify: bool,
    runner: String,
    inputs: String,
    machine: Value,
    before: Value,
    after: Value,
    traces: Vec<Trace>,
}
#[derive(Default)]
struct Ledger {
    history: History,
    head: String,
    batches: usize,
    boots: usize,
    verified_at: u64,
    profile: String,
}
impl Ledger {
    fn apply(&mut self, b: &Batch) -> Result<()> {
        let profile = hash(format!(
            "{}{}{}",
            b.inputs, b.runner, b.machine["host_kernel"]
        ));
        if self.batches != 0 {
            ensure!(
                self.profile == profile,
                "different inputs or host kernel; archive this database before starting another series"
            )
        }
        ensure!(b.verify || self.batches != 0, "verify first");
        let expected = if b.verify {
            checks()
        } else {
            self.history.jobs()
        };
        ensure!(
            !expected.is_empty() && b.traces.iter().map(|t| &t.job).eq(expected.iter()),
            "unexpected boot sequence"
        );
        let mut results = Vec::new();
        for t in &b.traces {
            ensure!(machine::args(&t.job) == t.args, "QEMU arguments changed");
            let r = evaluate(&t.job, &t.serial)?;
            if t.job.task != Task::Kernel {
                let mut ordinary = t.job.clone();
                ordinary.task = if t.job.task == Task::Control {
                    Task::Firmware
                } else {
                    Task::Kernel
                };
                if t.job.task != Task::Firmware {
                    ensure!(
                        evaluate(&ordinary, &t.serial).is_err(),
                        "false positive on negative control"
                    )
                }
            }
            if let Some(r) = r {
                results.push((t.job.clone(), r))
            }
        }
        if b.verify {
            self.verified_at = b.at;
        } else {
            self.history.record(&results)?
        }
        self.profile = profile;
        self.batches += 1;
        self.boots += expected.len();
        Ok(())
    }
    fn read(db: &Connection) -> Result<Self> {
        let mut ledger = Ledger::default();
        let mut q = db.prepare("SELECT id,digest,body FROM batches ORDER BY id")?;
        let mut rows = q.query([])?;
        while let Some(row) = rows.next()? {
            let id = usize::try_from(row.get::<_, i64>(0)?)?;
            let digest: String = row.get(1)?;
            let body: String = row.get(2)?;
            ensure!(
                ledger.batches + 1 == id && hash(format!("{}{body}", ledger.head)) == digest,
                "damaged batch {id}"
            );
            ledger.apply(&serde_json::from_str(&body)?)?;
            ledger.head = digest;
        }
        Ok(ledger)
    }
    fn summary(&self) -> Value {
        let policy = json!(self.history.policy);
        let mut best = Vec::new();
        for target in 0..3 {
            best.push(
                self.history
                    .pairs
                    .iter()
                    .flatten()
                    .filter(|r| r.plan / 64 == target)
                    .max_by_key(|t| (t.review, t.worst_match_bp + t.worst_mismatch_bp.min(0))),
            );
        }
        json!({"scope":"guest only","host_changes":0,"boots":self.boots,"batches":self.batches,
        "last_verification":self.verified_at,"pairs":self.history.pairs.len(),"max_pairs":96,
        "review":self.history.pairs.iter().flatten().filter(|t|t.review).count(),
        "targets":["zero","repeated word","equal pages"],"best":best,"head":self.head,
        "generation":self.history.pairs.len()/12,"active":policy["active"],"last_policy":policy["last"],
        "next":self.history.next(),"last_pair":self.history.pairs.last()})
    }
}
fn display(v: Value) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(&v)?);
    Ok(())
}
fn main() -> Result<()> {
    let action = env::args().nth(1).unwrap_or_else(|| "status".into());
    let home = std::path::PathBuf::from(env::var_os("HOME").context("HOME missing")?);
    let root = home.join(".local/share/climb-research");
    let state = home.join(".local/state/climb-research");
    let path = state.join("research.sqlite");
    let hold = state.join("paused");
    let pending = state.join("pending");
    match action.as_str() {
        "inspect" => return display(machine::inspect()),
        "pause" => {
            fs::write(hold, "paused")?;
            return Ok(());
        }
        "resume" => {
            if hold.try_exists()? {
                fs::remove_file(hold)?
            }
            return Ok(());
        }
        "status" | "audit" => {
            let mut report = if path.try_exists()? {
                let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
                let ledger = Ledger::read(&db)?;
                if action == "audit" {
                    let sums = manifest(&root)?;
                    let exe = hash(fs::read("/proc/self/exe")?);
                    let kernel = machine::inspect()["host_kernel"].clone();
                    ensure!(
                        ledger.profile == hash(format!("{sums}{exe}{kernel}")),
                        "active profile differs from recorded profile"
                    );
                }
                ledger.summary()
            } else {
                ensure!(action != "audit", "no verified sessions");
                Ledger::default().summary()
            };
            report["paused"] = json!(hold.try_exists()?);
            report["pending_or_interrupted"] = json!(pending.try_exists()?);
            return display(report);
        }
        "cycle" | "verify" => {}
        _ => bail!(
            "climb-research inspect | status | audit | pause | resume; run verify or cycle via systemd --user"
        ),
    }
    let verify = action == "verify";
    ensure!(
        fs::read_to_string("/proc/self/cgroup")?
            .contains(&format!("/climb-research@{action}.service"))
            && fs::read_to_string("/proc/self/status")?
                .lines()
                .any(|s| s == "NoNewPrivs:\t1"),
        "use the constrained systemd user service"
    );
    let lock = fs::File::open(
        env::var_os("CLIMB_PEER_LOCK").context("configure the shared benchmark lock")?,
    )?;
    lock.try_lock().context("another measurement is active")?;
    let machine = machine::inspect();
    ensure!(
        machine["profile_supported"] == true,
        "unsupported ARM64 profile"
    );
    ensure!(!hold.try_exists()?, "research paused");
    let mut db = Connection::open(&path)?;
    db.execute_batch("CREATE TABLE IF NOT EXISTS batches(id INTEGER PRIMARY KEY,digest TEXT NOT NULL,body TEXT NOT NULL);")?;
    let mut ledger = Ledger::read(&db)?;
    let jobs = if verify {
        checks()
    } else {
        ensure!(
            !pending.try_exists()? && ledger.batches > 0,
            "run verification before continuing"
        );
        ledger.history.jobs()
    };
    if jobs.is_empty() {
        return display(ledger.summary());
    }
    let mut batch = Batch {
        at: SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs(),
        verify,
        runner: hash(fs::read("/proc/self/exe")?),
        inputs: manifest(&root)?,
        machine,
        before: machine::guard()?,
        after: Value::Null,
        traces: vec![],
    };
    ensure!(
        ledger.batches == 0
            || ledger.profile
                == hash(format!(
                    "{}{}{}",
                    batch.inputs, batch.runner, batch.machine["host_kernel"]
                )),
        "profile changed; archive existing series first"
    );
    let prior_interruption = pending.try_exists()?;
    fs::write(&pending, action)?;
    let attempt = (|| -> Result<()> {
        for job in jobs {
            let serial = machine::run(&root.join("inputs"), &job)?;
            evaluate(&job, &serial).with_context(|| {
                format!(
                    "{job:?}: {}",
                    serial.lines().rev().take(4).collect::<Vec<_>>().join(" | ")
                )
            })?;
            batch.traces.push(Trace {
                args: machine::args(&job),
                job,
                serial,
            });
        }
        batch.after = machine::guard()?;
        Ok(())
    })();
    if let Err(error) = attempt {
        if error.is::<machine::Interrupted>() && !prior_interruption {
            fs::remove_file(pending)?;
            eprintln!("{error}");
            return Ok(());
        }
        return Err(error);
    }
    ensure!(
        !hold.try_exists()? && manifest(&root)? == batch.inputs,
        "paused or artifact drift"
    );
    ledger.apply(&batch)?;
    let body = serde_json::to_string(&batch)?;
    ledger.head = hash(format!("{}{body}", ledger.head));
    let tx = db.transaction()?;
    tx.execute(
        "INSERT INTO batches VALUES(?,?,?)",
        params![i64::try_from(ledger.batches)?, ledger.head, body],
    )?;
    tx.commit()?;
    fs::remove_file(pending)?;
    display(ledger.summary())
}
