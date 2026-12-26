use crate::evidence::{Boot, Task};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::io::{Read, Seek};
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

fn text(p: impl AsRef<Path>) -> String {
    fs::read_to_string(p)
        .unwrap_or_default()
        .trim_end_matches(['\n', '\0'])
        .to_string()
}
fn number(p: impl AsRef<Path>) -> Option<u64> {
    text(p).parse().ok()
}
fn smc() -> Option<PathBuf> {
    fs::read_dir("/sys/class/hwmon")
        .ok()?
        .flatten()
        .map(|e| e.path())
        .find(|p| text(p.join("name")) == "macsmc_hwmon")
}
pub fn inspect() -> Value {
    let mut groups:Vec<_>=fs::read_dir("/sys/devices/system/cpu/cpufreq").into_iter().flatten().flatten()
        .filter(|d|d.file_name().as_encoded_bytes().starts_with(b"policy"))
        .map(|d|{
        let p=d.path();
        json!({"cpus":text(p.join("affected_cpus")),"driver":text(p.join("scaling_driver")),
            "max_khz":number(p.join("cpuinfo_max_freq")),"schedutil_us":number(p.join("schedutil/rate_limit_us"))})
    }).collect();
    groups.sort_by_key(|g| g["cpus"].to_string());
    let size = Command::new("/usr/bin/getconf")
        .arg("PAGE_SIZE")
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok()?.trim().parse::<u64>().ok());
    let kvm = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/kvm")
        .is_ok();
    let model = text("/sys/firmware/devicetree/base/model");
    let profile = env::consts::ARCH == "aarch64"
        && model.contains("M2,")
        && size == Some(16384)
        && kvm
        && ["0 1 2 3", "4 5 6 7"].iter().all(|&cpus| {
            groups
                .iter()
                .any(|g| g["cpus"] == cpus && g["driver"] == "apple-cpufreq")
        });
    json!({"model":model,"arch":env::consts::ARCH,"host_kernel":text("/proc/sys/kernel/osrelease"),
        "page_size":size,"cpu_groups":groups,"kvm":kvm,"profile_supported":profile,
        "smc":smc().is_some(),"physical_deployment":false,"evidence":"guest only"})
}
#[derive(Debug)]
pub struct Interrupted(pub String);
impl std::fmt::Display for Interrupted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "research deferred: {}", self.0)
    }
}
impl std::error::Error for Interrupted {}
pub fn guard() -> Result<Value> {
    conditions().map_err(|e| Interrupted(e.to_string()).into())
}
fn conditions() -> Result<Value> {
    let state = PathBuf::from(env::var_os("HOME").context("missing home")?)
        .join(".local/state/climb-research");
    for name in ["paused", "cancel"] {
        ensure!(!state.join(name).try_exists()?, "{name}");
    }
    ensure!(
        text("/sys/class/power_supply/macsmc-ac/online") == "1",
        "off AC"
    );
    if let Some(journal) = env::var_os("CLIMB_PEER_JOURNAL") {
        ensure!(
            !Path::new(&journal).try_exists()?,
            "physical recovery pending"
        )
    }
    let path = smc().context("missing SMC")?;
    let sensor = |label: &str| {
        let i = (1..=16).find(|i| text(path.join(format!("temp{i}_label"))) == label)?;
        number(path.join(format!("temp{i}_input")))
    };
    let battery = sensor("Battery Hotspot").context("battery temperature unavailable")?;
    let regulator = sensor("Charge Regulator Temp").context("regulator temperature unavailable")?;
    ensure!(
        (1..40000).contains(&battery) && (1..60000).contains(&regulator),
        "board temperature outside limits"
    );
    let free = text("/proc/meminfo")
        .lines()
        .find_map(|l| {
            l.strip_prefix("MemAvailable:")?
                .split_whitespace()
                .next()?
                .parse::<u64>()
                .ok()
        })
        .context("memory unavailable")?;
    ensure!(free >= 1024 * 1024, "low free memory");
    let out = Command::new("/usr/bin/gdbus")
        .args([
            "call",
            "--timeout",
            "2",
            "--session",
            "--dest",
            "org.gnome.Mutter.IdleMonitor",
            "--object-path",
            "/org/gnome/Mutter/IdleMonitor/Core",
            "--method",
            "org.gnome.Mutter.IdleMonitor.GetIdletime",
        ])
        .output()?;
    ensure!(out.status.success(), "cannot confirm user idle");
    let ms = String::from_utf8(out.stdout)?
        .trim()
        .strip_prefix("(uint64 ")
        .and_then(|s| s.strip_suffix(",)"))
        .context("unexpected idle response")?
        .parse::<u64>()?;
    ensure!(ms >= 300000, "desktop active");
    let power = if text(path.join("power1_label")) == "Total System Power" {
        number(path.join("power1_input"))
    } else {
        None
    };
    Ok(
        json!({"battery_mC":battery,"regulator_mC":regulator,"available_kib":free,"idle_ms":ms,"system_uW":power}),
    )
}
pub const QEMU: &str = "/usr/bin/qemu-system-aarch64";
pub fn args(b: &Boot) -> Vec<String> {
    let mut cmd = vec!["-c".into(), b.cpu.to_string(), QEMU.into()];
    cmd.extend(
        [
            "-M",
            "virt",
            "-nodefaults",
            "-no-user-config",
            "-no-reboot",
            "-display",
            "none",
            "-monitor",
            "none",
            "-serial",
            "stdio",
            "-nic",
            "none",
            "-smp",
            "1",
            "-m",
            "256M",
            "-sandbox",
            "on,obsolete=deny,elevateprivileges=deny,spawn=deny,resourcecontrol=deny",
        ]
        .map(String::from),
    );
    if matches!(b.task, Task::Control | Task::Firmware) {
        let id = if b.task == Task::Firmware {
            "probe"
        } else {
            "control"
        };
        cmd.extend(format!("-accel tcg -cpu cortex-a72 -bios QEMU_EFI.fd -drive file={id}.fat,format=raw,if=none,readonly=on,id=esp -device virtio-blk-pci,drive=esp").split_whitespace().map(String::from));
    } else {
        let init = if b.task == Task::Failing {
            "bad"
        } else {
            "good"
        };
        cmd.extend(
            format!("-accel kvm -cpu host -kernel Image -initrd {init}.cpio -append")
                .split_whitespace()
                .map(String::from),
        );
        let filter = if b.task == Task::Missing {
            "kunit.filter_glob=absent"
        } else {
            ""
        };
        cmd.push(format!(
            "console=ttyAMA0 loglevel=7 panic=-1 {filter} climb_plan={} climb_seed={}",
            b.plan, b.seed
        ));
    }
    cmd
}
pub fn run(inputs: &Path, b: &Boot) -> Result<String> {
    ensure!(matches!(b.cpu, 0 | 4) && b.plan < 192, "invalid guest");
    guard()?;
    let tmp = format!("/tmp/climb-{}", std::process::id());
    let mut out = fs::OpenOptions::new()
        .create_new(true)
        .read(true)
        .write(true)
        .open(&tmp)?;
    fs::remove_file(&tmp)?;
    let mut child = Command::new("/usr/bin/taskset")
        .env_clear()
        .env("PATH", "/usr/bin")
        .current_dir(inputs)
        .args(args(b))
        .stdin(Stdio::null())
        .stderr(out.try_clone()?)
        .stdout(out.try_clone()?)
        .spawn()?;
    let start = Instant::now();
    let mut check = start;
    let result = (|| -> Result<String> {
        loop {
            ensure!(out.metadata()?.len() < 256 * 1024, "guest output overflow");
            if let Some(status) = child.try_wait()? {
                let mut log = String::new();
                out.rewind()?;
                out.take(256 * 1024).read_to_string(&mut log)?;
                ensure!(
                    status.success(),
                    "QEMU {status}: {}",
                    log.chars().take(220).collect::<String>()
                );
                return Ok(log);
            }
            if start.elapsed() > Duration::from_secs(25) {
                bail!("guest timeout")
            }
            if check.elapsed() >= Duration::from_millis(450) {
                guard()?;
                check = Instant::now();
            }
            thread::sleep(Duration::from_millis(30));
        }
    })();
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}
