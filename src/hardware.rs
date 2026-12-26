use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::Command,
};

pub type Settings = BTreeMap<String, String>;
pub fn read(p: impl AsRef<Path>) -> String {
    fs::read_to_string(p).unwrap_or_default().trim().to_owned()
}
pub fn number(p: impl AsRef<Path>) -> Option<u64> {
    read(p).parse().ok()
}
fn dirs(p: &str, prefix: &str) -> Vec<PathBuf> {
    let mut out: Vec<_> = fs::read_dir(p)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with(prefix))
        .map(|e| e.path())
        .collect();
    out.sort();
    out
}
const FREQ: &str = "/sys/devices/system/cpu/cpufreq";
const EPP: &str = "energy_performance_preference";
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Knob {
    pub label: String,
    pub original: String,
    pub choices: Vec<String>,
    pub files: Vec<PathBuf>,
}
pub type Knobs = BTreeMap<String, Knob>;

// The privileged guard discovers these paths itself. No client supplies a file name.
pub fn discover() -> Knobs {
    let mut groups = Knobs::new();
    let policies = dirs(FREQ, "policy");
    let base = |p: &Path| {
        number(p.join("base_frequency"))
            .or_else(|| number(p.join("cpuinfo_max_freq")))
            .unwrap_or_default()
    };
    // Keep very low frequency clusters distinct on three-tier CPUs. Avoid
    // treating per-core turbo bins as distinct classes on other machines.
    let tiers: std::collections::BTreeSet<_> = policies.iter().map(|p| base(p)).collect();
    let top = tiers.last().copied().unwrap_or_default();
    for p in policies {
        if p.file_name()
            .unwrap()
            .to_string_lossy()
            .trim_start_matches("policy")
            .parse::<u32>()
            .is_err()
        {
            continue;
        }
        let original = read(p.join(EPP));
        let available = read(p.join("energy_performance_available_preferences"));
        let allowed = [
            "performance",
            "balance_performance",
            "balance_power",
            "power",
        ];
        if !allowed.contains(&original.as_str())
            || read(p.join("scaling_governor")) == "performance"
        {
            continue;
        }
        let choices: Vec<_> = allowed
            .iter()
            .filter(|&&x| x != original && available.split_whitespace().any(|s| s == x))
            .map(|s| s.to_string())
            .collect();
        if choices.is_empty() {
            continue;
        }
        let class = if tiers.len() == 1 {
            "All cores".into()
        } else if tiers.len() <= 3 && number(p.join("base_frequency")).is_some() {
            format!("{} MHz base", base(&p) / 1000)
        } else if base(&p) == top {
            "Higher clock".into()
        } else {
            "Lower clock".into()
        };
        let key = format!("{class} · {original}");
        let group = groups.entry(key).or_insert_with(|| Knob {
            label: class,
            original,
            choices: choices.clone(),
            files: Vec::new(),
        });
        group.choices.retain(|x| choices.contains(x));
        group.files.push(p.join(EPP));
    }
    // Some ARM and passive frequency drivers expose a single schedutil timer.
    if groups.is_empty() {
        for path in dirs(FREQ, "policy")
            .into_iter()
            .map(|p| p.join("schedutil/rate_limit_us"))
            .chain([PathBuf::from(FREQ).join("schedutil/rate_limit_us")])
        {
            if let Some(n @ 100..=10000) = number(&path) {
                let canonical = fs::canonicalize(&path).unwrap_or(path);
                if !canonical.starts_with(FREQ) {
                    continue;
                }
                let group = groups
                    .entry(format!("schedutil · {n} μs"))
                    .or_insert_with(|| Knob {
                        label: "Frequency response".into(),
                        original: n.to_string(),
                        choices: [500, 1000, 2000, 4000]
                            .into_iter()
                            .filter(|&v| v != n)
                            .map(|v| v.to_string())
                            .collect(),
                        files: vec![],
                    });
                if !group.files.contains(&canonical) {
                    group.files.push(canonical)
                }
            }
        }
    }
    groups.retain(|_, k| !k.choices.is_empty());
    groups
}

pub fn ac() -> bool {
    let supplies = dirs("/sys/class/power_supply", "");
    let mut battery = false;
    let mut line = false;
    for d in supplies {
        let kind = read(d.join("type"));
        if kind == "Battery" && read(d.join("scope")) != "Device" {
            battery = true;
            if read(d.join("status")) == "Discharging" {
                return false;
            }
        }
        if matches!(
            kind.as_str(),
            "Mains" | "USB" | "USB_C" | "USB_PD" | "Wireless"
        ) && read(d.join("online")) == "1"
        {
            line = true
        }
    }
    let chassis = number("/sys/class/dmi/id/chassis_type");
    line || (!battery && matches!(chassis, Some(3..=7 | 13 | 15..=17 | 23 | 24 | 35 | 36)))
}
pub fn temperature() -> Option<f64> {
    let mut temps = vec![];
    for d in dirs("/sys/class/thermal", "thermal_zone") {
        let t = read(d.join("type")).to_ascii_lowercase();
        if t.contains("cpu") || t.contains("pkg") || t.contains("soc") {
            temps.push(number(d.join("temp")));
        }
    }
    for p in dirs("/sys/class/hwmon", "hwmon") {
        if matches!(
            read(p.join("name")).as_str(),
            "coretemp" | "k10temp" | "zenpower" | "macsmc_hwmon"
        ) {
            for file in dirs(p.to_str().unwrap_or(""), "temp") {
                if file.to_string_lossy().ends_with("_input") {
                    temps.push(number(file))
                }
            }
        }
    }
    temps
        .into_iter()
        .flatten()
        .filter(|n| (1000..=150000).contains(n))
        .max()
        .map(|x| x as f64 / 1000.)
}
pub fn meter() -> Option<PathBuf> {
    dirs("/sys/class/powercap", "intel-rapl:")
        .into_iter()
        .find(|p| read(p.join("name")) == "package-0" && p.join("energy_uj").exists())
}
pub fn profile() -> String {
    read("/etc/tuned/active_profile")
}
pub fn cpu_ticks() -> (u64, u64) {
    let t: Vec<u64> = read("/proc/stat")
        .lines()
        .next()
        .unwrap_or("")
        .split_whitespace()
        .skip(1)
        .take(8)
        .filter_map(|v| v.parse().ok())
        .collect();
    (t.iter().sum(), t.get(3).copied().unwrap_or_default())
}
pub fn desktop_idle(idle_since: &mut Option<std::time::Instant>) -> bool {
    let get = |args: &[&str]| {
        Command::new("/usr/bin/loginctl")
            .args(args)
            .output()
            .ok()
            .filter(|x| x.status.success())
            .map(|x| String::from_utf8_lossy(&x.stdout).trim().to_owned())
            .unwrap_or_default()
    };
    let session = get(&["show-seat", "seat0", "-p", "ActiveSession", "--value"]);
    if session.is_empty() || !session.chars().all(|c| c.is_ascii_alphanumeric()) {
        return false;
    }
    let hints = get(&[
        "show-session",
        &session,
        "-p",
        "IdleHint",
        "-p",
        "Class",
        "-p",
        "Active",
        "-p",
        "User",
    ]);
    if !["Active=yes", "Class=user"]
        .iter()
        .all(|s| hints.lines().any(|x| x == *s))
    {
        return false;
    }
    // GNOME can disable automatic screen blanking; in that case IdleHint
    // alone may never become true. Ask Mutter as the desktop user.
    if let Some(uid) = hints
        .lines()
        .find_map(|l| l.strip_prefix("User=")?.parse::<u32>().ok())
        .filter(|u| *u >= 1000)
    {
        let output = Command::new("/usr/bin/setpriv")
            .env_clear()
            .args([
                &format!("--reuid={uid}"),
                "--regid=65534",
                "--clear-groups",
                "--no-new-privs",
                "/usr/bin/gdbus",
                "call",
                "--timeout",
                "2",
                "--address",
                &format!("unix:path=/run/user/{uid}/bus"),
                "--dest",
                "org.gnome.Mutter.IdleMonitor",
                "--object-path",
                "/org/gnome/Mutter/IdleMonitor/Core",
                "--method",
                "org.gnome.Mutter.IdleMonitor.GetIdletime",
            ])
            .output();
        if let Ok(out) = output
            && out.status.success()
            && let Some(ms) = String::from_utf8_lossy(&out.stdout)
                .trim()
                .strip_prefix("(uint64 ")
                .and_then(|s| s.strip_suffix(",)"))
                .and_then(|s| s.parse::<u64>().ok())
        {
            *idle_since = None;
            return ms >= 300_000;
        }
    }
    // Require a full five minutes of reported idle time on other desktops.
    if !hints.lines().any(|line| line == "IdleHint=yes") {
        *idle_since = None;
        return false;
    }
    idle_since
        .get_or_insert_with(std::time::Instant::now)
        .elapsed()
        .as_secs()
        >= 300
}
pub fn inspect() -> serde_json::Value {
    let cpu = read("/proc/cpuinfo")
        .lines()
        .find_map(|l| {
            l.strip_prefix("model name")
                .and_then(|v| v.split_once(':'))
                .map(|x| x.1.trim().to_owned())
        })
        .unwrap_or_else(|| std::env::consts::ARCH.into());
    let mem = read("/proc/meminfo")
        .split_whitespace()
        .nth(1)
        .and_then(|x| x.parse::<f64>().ok())
        .unwrap_or_default();
    let model = read("/sys/class/dmi/id/product_version");
    let os = read("/etc/os-release")
        .lines()
        .find_map(|l| {
            l.strip_prefix("PRETTY_NAME=")
                .map(|s| s.trim_matches('"').to_owned())
        })
        .unwrap_or_default();
    let gpu: Vec<_> = dirs("/sys/bus/pci/devices", "")
        .into_iter()
        .filter(|d| read(d.join("class")).starts_with("0x03"))
        .map(|d| match read(d.join("vendor")).as_str() {
            "0x10de" => "NVIDIA",
            "0x8086" => "Intel",
            "0x1002" => "AMD",
            _ => "Other",
        })
        .collect();
    serde_json::json!({"model":if model.is_empty(){read("/sys/class/dmi/id/product_name")}else{model},
        "cpu":cpu,"threads":std::thread::available_parallelism().map_or(1,|n|n.get()),"gpu":gpu,
        "memory_gib":(mem/1048576.).round(),"kernel":read("/proc/sys/kernel/osrelease"),"os":os,
        "driver":read(format!("{FREQ}/policy0/scaling_driver")),"ac":ac(),"temperature":temperature(),
        "profile":profile(),"meter":meter().is_some(),"knobs":discover(),
        "zram":read("/proc/swaps").contains("/dev/zram")})
}
