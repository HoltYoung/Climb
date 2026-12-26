use crate::workload::Sample;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

pub const BLOCKS: usize = 8;
pub type Block = [Sample; 4];
#[derive(Clone, Serialize, Deserialize, Debug)]
pub struct Interval {
    pub pct: f64,
    pub low: f64,
    pub high: f64,
}
#[derive(Clone, Serialize, Deserialize, Debug)]
pub struct Verdict {
    pub score: Interval,
    pub interactive: Interval,
    pub throughput: Interval,
    pub energy: Option<Interval>,
    pub pass: bool,
    pub reason: String,
}
fn interval(v: &[f64]) -> Interval {
    // Independent units are complete ABBA/BAAB blocks, not samples within a block.
    let n = v.len() as f64;
    let mean = v.iter().sum::<f64>() / n;
    let half = 2.365 * (v.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / (n * (n - 1.))).sqrt();
    let gain = |x: f64| 100. * (1. - (-x).exp());
    Interval {
        pct: gain(mean),
        low: gain(mean - half),
        high: gain(mean + half),
    }
}
pub fn judge(goal: &str, blocks: &[Block], meter: bool) -> Result<Verdict> {
    ensure!(crate::GOALS.contains(&goal), "Unknown goal");
    ensure!(
        meter || matches!(goal, "performance" | "balanced"),
        "Energy meter required"
    );
    ensure!(blocks.len() == BLOCKS, "Incomplete experiment");
    let mut all = Vec::new();
    let mut single = Vec::new();
    let mut multi = Vec::new();
    let mut joules = Vec::new();
    for (i, b) in blocks.iter().enumerate() {
        let ratio = |f: fn(&Sample) -> f64| -> Result<f64> {
            let x = b.each_ref().map(f);
            ensure!(x.iter().all(|x| x.is_finite() && *x > 0.), "Invalid sample");
            let d = (x[0].ln() + x[3].ln() - x[1].ln() - x[2].ln()) / 2.;
            Ok(if i % 2 == 0 { d } else { -d })
        };
        let a = ratio(|x| x.interactive_ms)?;
        let c = ratio(|x| x.throughput_ms)?;
        single.push(a);
        multi.push(c);
        let t = (a + c) / 2.;
        let e = if meter {
            let e = ratio(|x| x.package_j.unwrap_or_default())?;
            joules.push(e);
            e
        } else {
            t
        };
        all.push(match goal {
            "performance" => t,
            "efficiency" => 0.8 * e + 0.2 * t,
            "quiet" => 0.8 * (e - ratio(|x| x.interactive_ms + x.throughput_ms)?) + 0.2 * t,
            _ => 0.6 * t + 0.4 * e,
        });
    }
    let score = interval(&all);
    let interactive = interval(&single);
    let throughput = interval(&multi);
    let energy = meter.then(|| interval(&joules));
    let limit = if matches!(goal, "efficiency" | "quiet") {
        8.
    } else {
        4.
    };
    let reason = if score.low <= 0. || score.pct < 2. {
        "Improvement too small or uncertain"
    } else if interactive.low < -limit || throughput.low < -limit {
        "Cannot rule out a task slowdown"
    } else if energy.as_ref().is_some_and(|e| e.low < -10.) {
        "Cannot rule out excess energy use"
    } else {
        "Passed"
    };
    Ok(Verdict {
        score,
        interactive,
        throughput,
        energy,
        pass: reason == "Passed",
        reason: reason.into(),
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reverse_orders_and_regressions() {
        for (ms, j, pass) in [
            (100., 100., false),
            (90., 90., true),
            (110., 40., false),
            (70., 130., false),
        ] {
            let blocks = crate::search::fixture(ms, j);
            assert_eq!(judge("balanced", &blocks, true).unwrap().pass, pass);
            assert!(judge("balanced", &blocks[..3], true).is_err());
        }
    }
    #[test]
    fn meter_wrap() {
        use crate::workload::energy;
        assert_eq!(energy(Some(99), Some(4), Some(100)), Some(0.000005));
        assert_eq!(energy(None, Some(1), Some(4)), None);
    }
    #[test]
    fn missing_energy_never_counts_as_savings() {
        let mut blocks = crate::search::fixture(92., 95.);
        blocks[1][0].package_j = None;
        assert!(judge("balanced", &blocks, true).is_err());
        assert!(judge("efficiency", &blocks, false).is_err());
        assert!(judge("balanced", &blocks, false).unwrap().pass);
    }
}
