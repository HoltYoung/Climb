//! Offline proposal, evidence retrieval and two-program comparisons.
use crate::{
    hardware::{Knobs, Settings},
    policy,
    stats::{self, Block, Verdict},
    workload::Sample,
};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeSet;

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct ResultRow {
    pub change: Settings,
    pub verdict: Verdict,
    pub stage: String,
    pub kept: bool,
    pub at: u64,
}
#[derive(Serialize, Deserialize)]
pub struct Study {
    pub knobs: Knobs,
    pub goal: String,
    pub meter: bool,
    pub baseline: Vec<Sample>,
    pub results: Vec<ResultRow>,
    pub best: Settings,
    pub best_score: f64,
    pub current: Option<Settings>,
    pub stage: String,
    pub blocks: Vec<Block>,
    pub race: policy::Race,
    pub queue: Vec<Settings>,
    pub picks: Vec<Settings>,
    pub pairs: usize,
    pub completed: Option<u64>,
    #[serde(default)]
    pub started: u64,
}

fn plans(knobs: &Knobs) -> Vec<Settings> {
    let mut choices = BTreeSet::new();
    for (k, knob) in knobs {
        for v in &knob.choices {
            let one = Settings::from([(k.clone(), v.clone())]);
            choices.insert(one.clone());
            // Compose two independently tunable groups and test the whole plan.
            for (other, group) in knobs.range(..k.clone()) {
                for w in &group.choices {
                    let mut plan = one.clone();
                    plan.insert(other.clone(), w.clone());
                    choices.insert(plan);
                }
            }
        }
    }
    choices.into_iter().collect()
}
impl Study {
    pub fn new(knobs: Knobs, goal: &str, meter: bool) -> Self {
        Self {
            knobs,
            goal: goal.into(),
            meter,
            baseline: vec![],
            results: vec![],
            best: Settings::new(),
            best_score: 0.,
            current: None,
            stage: "Calibration".into(),
            blocks: vec![],
            race: policy::Race::new(false),
            queue: vec![],
            picks: vec![],
            pairs: 0,
            completed: None,
            started: 0,
        }
    }
    pub fn total(&self) -> usize {
        plans(&self.knobs).len()
    }
    // Keep strategy learning but expire all evidence used to authorize a
    // setting. Recheck last week's best plan first, starting at stock.
    pub fn refresh_if_due(&mut self, at: u64) -> bool {
        if self.started == 0 {
            self.started = at;
            return false;
        }
        if at.saturating_sub(self.started) < 7 * 86400 {
            return false;
        }
        let mut next = Self::new(self.knobs.clone(), &self.goal, self.meter);
        next.race = self.race.clone();
        next.pairs = self.pairs;
        next.started = at;
        if !self.best.is_empty() {
            next.queue.push(self.best.clone())
        }
        *self = next;
        true
    }
    fn features(&self, plan: &Settings) -> Value {
        let past: Vec<_> = self
            .results
            .iter()
            .filter(|r| plan.iter().any(|(k, v)| r.change.get(k) == Some(v)))
            .collect();
        let credit = past
            .iter()
            .map(|x| x.verdict.score.low.clamp(-12., 12.))
            .sum::<f64>()
            / ((past.len() + 1) as f64 * 6.);
        let mut towards = 0.;
        for v in plan.values() {
            let speed = match v.as_str() {
                "performance" => 1.,
                "balance_performance" => 0.7,
                "balance_power" => 0.3,
                "power" => 0.,
                _ => 0.5,
            };
            towards += match self.goal.as_str() {
                "performance" => speed,
                "balanced" => 1. - (0.5_f64 - speed).abs(),
                _ => 1. - speed,
            };
        }
        json!({"novel":past.is_empty(),"credit":credit,"power":towards/plan.len() as f64,
            "weight":plan.keys().map(|k|self.knobs[k].files.len()).sum::<usize>() as f64/self.knobs.values().map(|k|k.files.len()).sum::<usize>().max(1) as f64,
            "cost":plan.len() as f64/2.})
    }
    fn two_picks(&self, plans: &[Settings]) -> Result<[usize; 2]> {
        let mut picks = [0, 0];
        for next in 1..plans.len() {
            for (i, pick) in picks.iter_mut().enumerate() {
                let rank: policy::Ranking = serde_json::from_value(json!({"race":self.race,
                    "items":[self.features(&plans[*pick]),self.features(&plans[next])]}))?;
                if policy::rank(rank).map_err(anyhow::Error::msg)?[i] == 1 {
                    *pick = next;
                }
            }
        }
        Ok(picks)
    }
    pub fn select(&mut self) -> Result<bool> {
        if self.current.is_some() {
            return Ok(true);
        }
        if self.queue.is_empty() {
            let left: Vec<_> = plans(&self.knobs)
                .into_iter()
                .filter(|p| !self.results.iter().any(|r| r.change == *p))
                .collect();
            if left.is_empty() {
                return Ok(false);
            }
            let [a, b] = self.two_picks(&left)?;
            self.picks = vec![left[a].clone(), left[b].clone()];
            self.queue = vec![left[a].clone()];
            if left.len() > 1 {
                let other = if a == b {
                    // Reserve one proposal for underexplored values.
                    (0..left.len())
                        .filter(|&i| i != a)
                        .min_by_key(|&i| {
                            self.results
                                .iter()
                                .filter(|r| left[i].iter().any(|(k, v)| r.change.get(k) == Some(v)))
                                .count()
                        })
                        .unwrap()
                } else {
                    b
                };
                self.queue.push(left[other].clone());
            } else {
                self.picks.clear();
            }
        }
        self.current = Some(self.queue.remove(0));
        self.stage = "Screen".into();
        Ok(true)
    }
    pub fn evaluate(&mut self, at: u64) -> Result<Option<ResultRow>> {
        let mut verdict = stats::judge(&self.goal, &self.blocks, self.meter)?;
        self.blocks.clear();
        if verdict.pass && self.stage == "Screen" {
            self.stage = "Confirmation".into();
            return Ok(None);
        }
        let change = self.current.take().context("Missing trial")?;
        let kept =
            self.stage == "Confirmation" && verdict.pass && verdict.score.low > self.best_score;
        if kept {
            self.best_score = verdict.score.low;
            self.best = change.clone();
            verdict.reason = "Passed both workloads; best lower bound so far".into();
        } else if verdict.pass {
            verdict.reason = "Passed but did not beat the current lower bound".into();
        }
        let row = ResultRow {
            change,
            stage: self.stage.clone(),
            verdict,
            kept,
            at,
        };
        self.results.push(row.clone());
        if self.queue.is_empty() && self.picks.len() == 2 {
            let utility = |plan: &Settings| {
                self.results
                    .iter()
                    .find(|r| r.change == *plan)
                    .map_or(0., |r| {
                        if r.verdict.pass {
                            0.5 + 0.005 * r.verdict.score.low
                        } else {
                            0.
                        }
                    })
            };
            let observation = serde_json::from_value(
                json!({"race":self.race,"active":utility(&self.picks[0]),"challenger":utility(&self.picks[1])}),
            )?;
            self.race =
                serde_json::from_value(policy::observe(observation).map_err(anyhow::Error::msg)?)?;
            self.picks.clear();
            self.pairs += 1;
        }
        Ok(Some(row))
    }
}

pub fn fixture(ms: f64, j: f64) -> Vec<Block> {
    (0..stats::BLOCKS)
        .map(|i| {
            std::array::from_fn(|k| {
                let changed = (k == 1 || k == 2) ^ (i % 2 == 1);
                let t = if changed { ms } else { 100. };
                Sample {
                    interactive_ms: t,
                    throughput_ms: t,
                    package_j: Some(if changed { j } else { 100. }),
                    temperature_c: Some(60.),
                }
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn confirmation_and_expiry_fail_closed() {
        let mut s = Study::new(Knobs::new(), "balanced", true);
        s.refresh_if_due(100);
        let plan = Settings::from([("group".into(), "power".into())]);
        s.current = Some(plan.clone());
        s.stage = "Screen".into();
        s.blocks = fixture(91., 89.);
        assert!(s.evaluate(110).unwrap().is_none());
        assert!(s.best.is_empty());
        s.blocks = fixture(105., 110.);
        assert!(!s.evaluate(111).unwrap().unwrap().kept);
        assert!(s.best.is_empty());
        s.best = plan.clone();
        s.pairs = 3;
        assert!(!s.refresh_if_due(101));
        assert!(s.refresh_if_due(100 + 7 * 86400));
        assert!(s.best.is_empty() && s.results.is_empty());
        assert_eq!(s.pairs, 3);
        assert!(s.select().unwrap());
        assert_eq!(s.current, Some(plan));
        assert_eq!(s.stage, "Screen");
    }
}
