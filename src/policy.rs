//! Editable programs are data. A host program sums weighted features; a
//! guest program is a sequence of traversal transformations. Neither can
//! read test inputs, modify the evaluator, or invoke external programs.
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
fn budget(n: usize) -> usize {
    match n {
        0..=4 => 3,
        5..=12 => 2,
        _ => 1,
    }
}
const GUEST: &[&str] = &[
    "cross",
    "probe",
    "shuffle",
    "resize",
    "split",
    "flip",
    "translate",
    "trim",
    "rotate",
    "interleave",
];
const HOST: &[&str] = &["novel", "credit", "power", "weight", "cost"];

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Term {
    pub op: String,
    pub weight: i32,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Program(pub Vec<Term>);
impl Program {
    pub fn validate(&self, guest: bool) -> Result<(), String> {
        let allowed = if guest { GUEST } else { HOST };
        if !(1..=6).contains(&self.0.len()) {
            return Err("program size".into());
        }
        for (i, t) in self.0.iter().enumerate() {
            if !allowed.contains(&t.op.as_str())
                || !(1..=5).contains(&t.weight)
                || self.0[..i].iter().any(|x| x.op == t.op)
            {
                return Err("unsupported or duplicate instruction".into());
            }
        }
        Ok(())
    }
    pub fn score(&self, novel: bool, credit: f64, power: f64, weight: f64, cost: f64) -> f64 {
        self.0
            .iter()
            .map(|t| {
                t.weight as f64
                    * match t.op.as_str() {
                        "novel" => f64::from(novel),
                        "credit" => credit,
                        "power" => power,
                        "weight" => weight,
                        "cost" => -cost,
                        _ => 0.,
                    }
            })
            .sum()
    }
    fn distance(&self, other: &Self, guest: bool) -> usize {
        if guest {
            // Levenshtein distance: a deletion really is one edit.
            let mut row: Vec<_> = (0..=other.0.len()).collect();
            for (i, a) in self.0.iter().enumerate() {
                let old = row.clone();
                row[0] = i + 1;
                for (j, b) in other.0.iter().enumerate() {
                    row[j + 1] = (old[j] + usize::from(a != b)).min(1 + old[j + 1].min(row[j]));
                }
            }
            row[other.0.len()]
        } else {
            HOST.iter()
                .filter(|op| {
                    self.0.iter().find(|t| t.op == **op) != other.0.iter().find(|t| t.op == **op)
                })
                .count()
        }
    }
}
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Race {
    guest: bool,
    pub active: Program,
    pub challenger: Program,
    generation: usize,
    pairs: Vec<f64>,
    credit: BTreeMap<String, (usize, f64)>,
    previous: Option<Program>,
    last: Option<Value>,
    pub proposed_by: String,
}
fn program(ops: &[(&str, i32)]) -> Program {
    Program(
        ops.iter()
            .map(|(op, weight)| Term {
                op: op.to_string(),
                weight: *weight,
            })
            .collect(),
    )
}
impl Race {
    pub fn new(guest: bool) -> Self {
        let (active, challenger) = if guest {
            (
                program(&[("cross", 5), ("shuffle", 3), ("split", 2)]),
                program(&[("cross", 5), ("trim", 3), ("interleave", 2)]),
            )
        } else {
            (
                program(&[("novel", 2), ("power", 3), ("weight", 2), ("cost", 1)]),
                program(&[("credit", 3), ("power", 2), ("weight", 2), ("cost", 1)]),
            )
        };
        Self {
            guest,
            active,
            challenger,
            generation: 0,
            pairs: vec![],
            credit: BTreeMap::new(),
            previous: None,
            last: None,
            proposed_by: "initial contrast".into(),
        }
    }
    fn validate(&self) -> Result<(), String> {
        self.active.validate(self.guest)?;
        self.challenger.validate(self.guest)?;
        if !(1..=budget(self.generation + 1))
            .contains(&self.active.distance(&self.challenger, self.guest))
        {
            return Err("inert or excessive program rewrite".into());
        }
        Ok(())
    }
    fn mutate(&self) -> Program {
        let mut p = self.active.clone();
        let i = self.generation % p.0.len();
        if self.generation.is_multiple_of(4) && p.0.len() > 1 {
            p.0.remove(i);
        } else {
            let ops = if self.guest { GUEST } else { HOST };
            let value = |op: &str| {
                let (n, v) = self.credit.get(op).copied().unwrap_or_default();
                v / (n + 1) as f64
                    + (2. * ((self.generation + 2) as f64).ln() / (n + 1) as f64).sqrt()
            };
            if let Some(op) = ops
                .iter()
                .filter(|op| !p.0.iter().any(|t| t.op == **op))
                .max_by(|a, b| value(a).total_cmp(&value(b)))
            {
                let t = Term {
                    op: op.to_string(),
                    weight: 3,
                };
                if p.0.len() < 5 && (!self.guest || self.generation % 3 == 1) {
                    p.0.push(t);
                } else if self.guest {
                    p.0[i] = t;
                } else {
                    p.0[i].weight = p.0[i].weight % 5 + 1;
                }
            } else {
                p.0[i].weight = p.0[i].weight % 5 + 1;
            }
        }
        p
    }
}

#[derive(Deserialize)]
pub struct Observation {
    race: Race,
    active: f64,
    challenger: f64,
}
pub fn observe(o: Observation) -> Result<Value, String> {
    let mut race = o.race;
    race.validate()?;
    if !(0.0..=1.0).contains(&o.active) || !(0.0..=1.0).contains(&o.challenger) {
        return Err("invalid utility".into());
    }
    race.pairs.push(o.challenger - o.active);
    // Fixed horizon. First half screens; second half must confirm on fresh
    // trials. Estimates are selection heuristics, never laptop confidence intervals.
    if race.pairs.len() == 12 {
        let mean = |x: &[f64]| x.iter().sum::<f64>() / x.len() as f64;
        let delta = mean(&race.pairs);
        let margin =
            2.201 * (race.pairs.iter().map(|d| (d - delta).powi(2)).sum::<f64>() / 132.).sqrt();
        let growth = race.challenger.0.len() as f64 - race.active.0.len() as f64;
        let floor = 0.02 + 0.015 * growth.max(0.).powi(2);
        let confirm = mean(&race.pairs[6..]);
        let accept = mean(&race.pairs[..6]) > 0. && confirm > 0. && delta - margin > floor;
        let prune = growth < 0.
            && delta - margin >= 0.
            && confirm >= 0.
            && race.pairs.iter().any(|d| *d > 0.);
        let promoted = accept || prune;
        race.last = Some(json!({"generation":race.generation,"before":race.active,
            "candidate":race.challenger,"delta":delta,"margin":margin,"confirmation":confirm,
            "pairs":race.pairs,"promoted":promoted,"author":race.proposed_by}));
        for term in &race.challenger.0 {
            if !race.active.0.contains(term) {
                let entry = race.credit.entry(term.op.clone()).or_default();
                entry.0 += 1;
                entry.1 += delta;
            }
        }
        if promoted {
            race.previous = Some(race.active);
            race.active = race.challenger.clone();
        }
        race.pairs.clear();
        race.generation += 1;
        race.challenger = race.mutate();
        race.proposed_by = "local search".into();
        race.validate()?;
    }
    Ok(json!(race))
}
#[derive(Deserialize)]
struct Features {
    novel: bool,
    credit: f64,
    power: f64,
    weight: f64,
    cost: f64,
}
#[derive(Deserialize)]
pub struct Ranking {
    race: Race,
    items: Vec<Features>,
}
pub fn rank(r: Ranking) -> Result<Value, String> {
    r.race.validate()?;
    if r.race.guest || r.items.len() != 2 {
        return Err("need two host candidates".into());
    }
    let pick = |p: &Program| {
        let score = |f: &Features| p.score(f.novel, f.credit, f.power, f.weight, f.cost);
        usize::from(score(&r.items[1]) > score(&r.items[0]))
    };
    Ok(json!([pick(&r.race.active), pick(&r.race.challenger)]))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn trial(guest: bool, second: f64) -> Race {
        let mut r = Race::new(guest);
        for i in 0..12 {
            r = serde_json::from_value(
                observe(Observation {
                    race: r,
                    active: 0.2,
                    challenger: if i < 6 { 0.9 } else { second },
                })
                .unwrap(),
            )
            .unwrap();
        }
        r
    }
    #[test]
    fn no_adoption_on_reversal() {
        assert_eq!(trial(true, 0.).active, Race::new(true).active);
        assert_eq!(trial(false, 0.9).active, Race::new(false).challenger);
    }
    #[test]
    fn repeated_generation_and_pruning() {
        for guest in [false, true] {
            let mut r = Race::new(guest);
            for i in 0..1200 {
                r = serde_json::from_value(
                    observe(Observation {
                        race: r,
                        active: 0.1,
                        challenger: if i % 24 < 12 { 0.9 } else { 0. },
                    })
                    .unwrap(),
                )
                .unwrap();
            }
        }
    }
    #[test]
    fn rejects_task_specific_and_inert_code() {
        let mut r = Race::new(false);
        r.challenger = r.active.clone();
        assert!(r.validate().is_err());
        r.challenger = program(&[("check_fixture", 1)]);
        assert!(r.validate().is_err());
    }
}
