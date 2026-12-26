//! Root side: a bounded request channel, fixed sysfs locations and read-back
//! verification. The benchmark, storage and search never run as root.
use crate::hardware::{self as hw, Knobs, Settings};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

const JOURNAL: &str = "/var/lib/climb-guard/undo.json";
const ALERT: &str = "/run/climb/recovery-needed";
pub const MODE: &str = "/var/lib/climb-guard/mode.json";
#[derive(Serialize, Deserialize)]
struct Entry {
    file: PathBuf,
    old: String,
    new: String,
}
#[derive(Serialize, Deserialize)]
struct Journal {
    boot: String,
    entries: Vec<Entry>,
}
fn boot() -> String {
    hw::read("/proc/sys/kernel/random/boot_id")
}
pub fn atomic(p: &Path, body: &[u8]) -> Result<()> {
    let tmp = p.with_extension("new");
    let mut f = fs::File::create(&tmp)?;
    f.write_all(body)?;
    f.sync_all()?;
    fs::rename(tmp, p)?;
    fs::File::open(p.parent().unwrap())?.sync_all()?;
    Ok(())
}
fn change(file: &Path, value: &str) -> Result<()> {
    fs::write(file, value).with_context(|| format!("Cannot set {}", file.display()))?;
    ensure!(hw::read(file) == value, "Driver did not accept {value}");
    Ok(())
}
fn prepare(knobs: &Knobs, s: &Settings) -> Result<Journal> {
    let mut entries = Vec::new();
    for (key, value) in s {
        let k = knobs.get(key).context("Unknown tuning group")?;
        ensure!(k.choices.contains(value), "Unsupported value");
        for file in &k.files {
            ensure!(hw::read(file) == k.original, "Baseline changed");
            entries.push(Entry {
                file: file.clone(),
                old: k.original.clone(),
                new: value.clone(),
            });
        }
    }
    let boot = boot();
    ensure!(!boot.is_empty(), "Cannot identify current boot");
    Ok(Journal { boot, entries })
}
fn undo(j: &Journal) -> Result<()> {
    let current_boot = boot();
    ensure!(
        !current_boot.is_empty() && !j.boot.is_empty(),
        "Cannot verify boot for recovery"
    );
    if j.boot != current_boot {
        return Ok(());
    } // sysfs is reset by the kernel on boot
    let mut failed = vec![];
    for e in j.entries.iter().rev() {
        let current = hw::read(&e.file);
        if current.is_empty() || (current == e.new && change(&e.file, &e.old).is_err()) {
            failed.push(e.file.display().to_string());
        }
        // A different value belongs to the user or power manager. Leave it alone.
    }
    ensure!(failed.is_empty(), "Recovery incomplete: {failed:?}");
    Ok(())
}
pub fn recover() -> Result<()> {
    if Path::new(JOURNAL).try_exists()? {
        fs::write(ALERT, "pending")?;
        let journal: Journal = serde_json::from_slice(&fs::read(JOURNAL)?)?;
        undo(&journal)?;
        fs::remove_file(JOURNAL)?;
    }
    if Path::new(ALERT).try_exists()? {
        fs::remove_file(ALERT)?;
    }
    Ok(())
}
fn install(j: &Journal) -> Result<()> {
    if j.entries.is_empty() {
        return Ok(());
    }
    ensure!(!Path::new(JOURNAL).try_exists()?, "Outstanding recovery");
    atomic(Path::new(JOURNAL), &serde_json::to_vec(j)?)?;
    for e in &j.entries {
        ensure!(
            hw::read(&e.file) == e.old,
            "Power manager changed the baseline"
        );
        change(&e.file, &e.new)?;
    }
    Ok(())
}

#[derive(Serialize, Deserialize, Debug)]
pub enum Request {
    State,
    Begin(Settings),
    End,
    Hold(Settings),
    Release,
}
#[derive(Serialize, Deserialize, Debug, Default)]
pub struct Reply {
    pub wait: String,
    pub knobs: Knobs,
    pub profile: String,
    pub energy: Option<u64>,
    pub range: Option<u64>,
    pub temp: Option<f64>,
    pub held: Settings,
}
struct Guard {
    knobs: Knobs,
    profile: String,
    trial: bool,
    held: Settings,
    interrupted: bool,
    last_active: Instant,
    idle_since: Option<Instant>,
    ticks: (u64, u64),
    boot_time: Instant,
    meter: Option<PathBuf>,
}
impl Guard {
    fn new() -> Self {
        Self {
            knobs: Knobs::new(),
            profile: hw::profile(),
            trial: false,
            held: Settings::new(),
            interrupted: false,
            last_active: Instant::now(),
            idle_since: None,
            ticks: hw::cpu_ticks(),
            boot_time: Instant::now(),
            meter: hw::meter(),
        }
    }
    fn restore(&mut self) -> Result<()> {
        recover()?;
        self.held.clear();
        self.trial = false;
        Ok(())
    }
    fn valid(&self) -> bool {
        self.profile == hw::profile()
            && self.knobs.iter().all(|(id, k)| {
                let v = self.held.get(id).unwrap_or(&k.original);
                k.files.iter().all(|p| hw::read(p) == *v)
            })
    }
    fn limits(&mut self, idle: bool) -> String {
        let t = hw::temperature();
        if !hw::ac() {
            self.last_active = Instant::now();
            return "Connect the charger".into();
        }
        if t.is_none() {
            return "No supported CPU temperature sensor".into();
        }
        if t.unwrap()
            >= if self.trial || !self.held.is_empty() {
                90.
            } else {
                78.
            }
        {
            return "Cooling down".into();
        }
        if idle {
            if !hw::desktop_idle(&mut self.idle_since) {
                self.last_active = Instant::now();
                return "Waiting for the desktop to be idle".into();
            }
            if self.last_active.elapsed().as_secs() < 60 {
                return "Allowing the idle desktop to settle".into();
            }
        }
        String::new()
    }
    fn monitor(&mut self) -> Result<()> {
        if (self.trial || !self.held.is_empty())
            && (!self.limits(self.trial).is_empty() || !self.valid())
        {
            self.interrupted = self.trial;
            self.restore()?;
            self.last_active = Instant::now();
        }
        Ok(())
    }
    fn handle(&mut self, req: Request) -> Result<Reply> {
        // Keep calls to logind/Mutter out of the package energy interval.
        let end_energy = if matches!(req, Request::End) {
            self.meter
                .as_ref()
                .and_then(|m| hw::number(m.join("energy_uj")))
        } else {
            None
        };
        self.monitor()?;
        let mut r = Reply::default();
        match req {
            Request::State => {
                ensure!(!self.trial, "Measurement in progress");
                if self.held.is_empty() {
                    self.knobs = hw::discover();
                    self.profile = hw::profile();
                }
                r.wait = self.limits(true);
                let ticks = hw::cpu_ticks();
                let total = ticks.0.saturating_sub(self.ticks.0);
                let idle = ticks.1.saturating_sub(self.ticks.1);
                self.ticks = ticks;
                if r.wait.is_empty() && (total == 0 || idle as f64 / (total as f64) < 0.90) {
                    r.wait = "Waiting for background CPU activity to settle".into();
                }
                r.knobs = self.knobs.clone();
                r.profile = self.profile.clone();
                r.energy = self
                    .meter
                    .as_ref()
                    .and_then(|m| hw::number(m.join("energy_uj")));
                r.range = self
                    .meter
                    .as_ref()
                    .and_then(|m| hw::number(m.join("max_energy_range_uj")));
                if self.boot_time.elapsed().as_secs() < 3 && r.wait.is_empty() {
                    r.wait = "Checking power and desktop activity".into()
                }
            }
            Request::Begin(ref s) | Request::Hold(ref s) => {
                let trial = matches!(req, Request::Begin(_));
                ensure!(!self.trial, "Overlapping requests");
                self.restore()?;
                self.interrupted = false;
                r.wait = self.limits(trial);
                if r.wait.is_empty() && !self.valid() {
                    r.wait = "Power profile changed".into()
                }
                if r.wait.is_empty() {
                    let j = prepare(&self.knobs, s)?;
                    install(&j)?;
                    self.held = s.clone();
                    self.trial = trial;
                    if trial {
                        thread::sleep(Duration::from_millis(350));
                        self.monitor()?;
                        if self.interrupted {
                            r.wait = "Trial interrupted during setup".into();
                            return Ok(r);
                        }
                    }
                    r.temp = hw::temperature();
                    r.range = self
                        .meter
                        .as_ref()
                        .and_then(|m| hw::number(m.join("max_energy_range_uj")));
                    r.energy = self
                        .meter
                        .as_ref()
                        .and_then(|m| hw::number(m.join("energy_uj")));
                }
            }
            Request::End => {
                r.energy = end_energy;
                if self.interrupted || !self.trial {
                    r.wait = "Interrupted sample discarded".into();
                }
                self.restore()?;
            }
            Request::Release => {
                self.restore()?;
            }
        }
        if r.temp.is_none() {
            r.temp = hw::temperature();
        }
        r.held = self.held.clone();
        Ok(r)
    }
}
pub fn supervise() -> Result<()> {
    recover()?;
    let mode: crate::Mode = serde_json::from_slice(&fs::read(MODE)?)?;
    ensure!(crate::GOALS.contains(&mode.goal.as_str()), "Bad goal");
    let mut child = Command::new("/usr/bin/setpriv")
        .args([
            "--reuid=climb-lab",
            "--regid=climb-lab",
            "--clear-groups",
            "--no-new-privs",
            "/usr/bin/climb",
            "worker",
        ])
        .env_clear()
        .env("CLIMB_MODE", serde_json::to_string(&mode)?)
        .current_dir(crate::DIRECTORY)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut input = child.stdin.take().unwrap();
    let output = child.stdout.take().unwrap();
    let (tx, rx) = mpsc::sync_channel(1);
    thread::spawn(move || {
        use std::io::Read;
        let mut lines = BufReader::new(output);
        loop {
            let mut buf = String::new();
            if !matches!((&mut lines).take(8192).read_line(&mut buf), Ok(1..))
                || !buf.ends_with('\n')
                || tx.send(buf).is_err()
            {
                break;
            }
        }
    });
    let result = (|| -> Result<()> {
        let mut g = Guard::new();
        let notify = std::env::var_os("NOTIFY_SOCKET")
            .map(|path| -> Result<_> {
                let socket = std::os::unix::net::UnixDatagram::unbound()?;
                socket.connect(path)?;
                Ok(socket)
            })
            .transpose()?;
        let mut last = Instant::now();
        loop {
            if let Some(sock) = &notify {
                sock.send(b"WATCHDOG=1")?;
            }
            match rx.recv_timeout(Duration::from_secs(1)) {
                Ok(line) => {
                    let reply = g.handle(serde_json::from_str(&line)?)?;
                    writeln!(input, "{}", serde_json::to_string(&reply)?)?;
                    last = Instant::now();
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    ensure!(last.elapsed().as_secs() < 45, "Worker heartbeat expired");
                    g.monitor()?;
                }
                Err(_) => bail!("Worker exited"),
            }
        }
    })();
    let _ = child.kill();
    let _ = child.wait();
    recover()?;
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn recovery_is_conditional_and_repeatable() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("pref");
        fs::write(&p, "old").unwrap();
        let k = Knobs::from([(
            "cpu".into(),
            hw::Knob {
                label: "cpu".into(),
                original: "old".into(),
                choices: vec!["new".into()],
                files: vec![p.clone()],
            },
        )]);
        let j = prepare(&k, &Settings::from([("cpu".into(), "new".into())])).unwrap();
        assert!(prepare(&k, &Settings::from([("cpu".into(), "bad".into())])).is_err());
        assert!(prepare(&k, &Settings::from([("../untrusted".into(), "new".into())])).is_err());
        change(&p, "new").unwrap();
        undo(&j).unwrap();
        undo(&j).unwrap();
        assert_eq!(hw::read(&p), "old");
        change(&p, "external").unwrap();
        undo(&j).unwrap();
        assert_eq!(hw::read(&p), "external");
    }
}
