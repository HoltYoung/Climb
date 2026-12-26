use crate::evidence::{Boot, ResultSet, Task};
use crate::policy::{self, Program, Race};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::json;

#[derive(Serialize, Deserialize, Default)]
pub struct History {
    pub pairs: Vec<[Trial; 2]>,
    pub policy: Option<Race>,
}
#[derive(Serialize, Deserialize)]
pub struct Trial {
    pub plan: u32,
    pub worst_match_bp: i64,
    pub worst_mismatch_bp: i64,
    pub review: bool,
}
impl Trial {
    fn utility(&self) -> f64 {
        let score = self.worst_match_bp + self.worst_mismatch_bp.min(0);
        (0.5 + score as f64 / 20000.).clamp(0., 1.)
    }
}
fn mutate(parent: u32, other: u32, op: &str) -> u32 {
    match op {
        "cross" => (parent & 0b111000) | (other & 7),
        "probe" => parent ^ 8,
        "shuffle" => parent ^ 4,
        "resize" => parent ^ 3,
        "split" => parent ^ 32,
        "flip" => parent ^ 16,
        "translate" => (parent & 60) | ((parent + 1) & 3),
        "trim" => parent & 7,
        "rotate" => ((parent << 1) | (parent >> 5)) & 63,
        "interleave" => parent ^ 40,
        _ => unreachable!(),
    }
}
impl History {
    pub fn next(&self) -> Option<[u32; 2]> {
        let n = self.pairs.len();
        if n >= 96 {
            return None;
        }
        let base = (n % 3) as u32 * 64;
        let mut seen: Vec<_> = self
            .pairs
            .iter()
            .flatten()
            .filter(|t| t.plan / 64 == base / 64)
            .collect();
        seen.sort_by(|a, b| b.utility().total_cmp(&a.utility()));
        let rank = |i: usize| seen.get(i).map_or([2, 57][i], |t| t.plan % 64);
        let mut used: Vec<_> = seen.iter().map(|t| t.plan % 64).collect();
        let race = self.policy.clone().unwrap_or_else(|| Race::new(true));
        let mut propose = |p: &Program| {
            let mut score = [0; 64];
            let mut parent = rank(0);
            for term in &p.0 {
                parent = mutate(parent, rank(1), &term.op);
                score[parent as usize] += term.weight;
            }
            let choice = (0..64)
                .filter(|i| !used.contains(i))
                .max_by_key(|&i| (score[i as usize], (i * 37 + n as u32 * 11) % 64))
                .unwrap();
            used.push(choice);
            choice + base
        };
        // Alternate which strategy has priority when both propose the same plan.
        Some(if n.is_multiple_of(2) {
            [propose(&race.active), propose(&race.challenger)]
        } else {
            let c = propose(&race.challenger);
            [propose(&race.active), c]
        })
    }
    pub fn jobs(&self) -> Vec<Boot> {
        let Some(plans) = self.next() else {
            return vec![];
        };
        let n = self.pairs.len() as u32;
        let mut boots = Vec::new();
        for seed in [37 + n * 17, 9301 + n * 41] {
            for cpu in [0, 4] {
                let mut order = plans;
                if (n + cpu / 4) % 2 == 1 {
                    order.reverse()
                }
                for plan in order {
                    boots.push(Boot {
                        task: Task::Kernel,
                        cpu,
                        plan,
                        seed,
                    })
                }
            }
        }
        boots
    }
    pub fn record(&mut self, results: &[(Boot, ResultSet)]) -> Result<()> {
        ensure!(
            results.len() == 8 && results.iter().map(|r| &r.0).eq(self.jobs().iter()),
            "incomplete or out of order pair"
        );
        let pair = self.next().unwrap().map(|plan| {
            let runs: Vec<_> = results
                .iter()
                .filter(|r| r.0.plan == plan)
                .map(|r| &r.1)
                .collect();
            Trial {
                plan,
                review: runs.iter().all(|r| r.passes()),
                worst_match_bp: runs.iter().map(|r| r.gains[0]).min().unwrap(),
                worst_mismatch_bp: runs
                    .iter()
                    .flat_map(|r| r.gains[1..].iter().copied())
                    .min()
                    .unwrap(),
            }
        });
        let race = self.policy.clone().unwrap_or_else(|| Race::new(true));
        let observation = serde_json::from_value(
            json!({"race":race,"active":pair[0].utility(),"challenger":pair[1].utility()}),
        )?;
        self.policy = Some(serde_json::from_value(
            policy::observe(observation).map_err(anyhow::Error::msg)?,
        )?);
        self.pairs.push(pair);
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exhaustive_and_bounded() {
        let mut h = History::default();
        assert!(h.record(&[]).is_err());
        while let Some([a, b]) = h.next() {
            assert_eq!(a / 64, b / 64);
            let results: Vec<_> = h
                .jobs()
                .into_iter()
                .map(|j| {
                    (
                        j,
                        ResultSet {
                            wins: 8,
                            gains: [600; 5],
                        },
                    )
                })
                .collect();
            h.record(&results).unwrap();
        }
        let mut ids: Vec<_> = h.pairs.iter().flatten().map(|r| r.plan).collect();
        ids.sort();
        assert_eq!(ids, (0..192).collect::<Vec<_>>());
        assert_eq!(json!(h.policy)["generation"], 8);
    }
}
