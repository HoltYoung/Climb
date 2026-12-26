use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Task {
    Firmware,
    Control,
    Missing,
    Failing,
    Kernel,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Boot {
    pub task: Task,
    pub cpu: u32,
    pub plan: u32,
    pub seed: u32,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ResultSet {
    // Median time reductions in basis points: match, first, last, two interior.
    pub gains: [i64; 5],
    pub wins: usize,
}
impl ResultSet {
    pub fn passes(&self) -> bool {
        self.wins >= 7 && self.gains[0] >= 500 && self.gains[1..].iter().all(|v| *v >= -200)
    }
}
fn one(lines: &[&str], item: &str) -> Result<()> {
    ensure!(
        lines.iter().filter(|&&s| s == item).count() == 1,
        "missing or duplicated: {item}"
    );
    Ok(())
}
pub fn evaluate(b: &Boot, log: &str) -> Result<Option<ResultSet>> {
    let lines: Vec<_> = log.lines().map(str::trim).collect();
    for bad in [
        "Oops:",
        "Kernel panic",
        "BUG:",
        "WARNING:",
        "Call trace:",
        "Bail out!",
        "CLIMB UEFI FAIL",
        "qemu-system-aarch64:",
    ] {
        ensure!(!log.contains(bad), "guest diagnostic: {bad}");
    }
    if matches!(b.task, Task::Control | Task::Firmware) {
        let expected = if b.task == Task::Control {
            "CLIMB UEFI CONTROL"
        } else {
            "CLIMB UEFI PASS"
        };
        let markers: Vec<_> = lines
            .iter()
            .copied()
            .filter(|l| l.contains("CLIMB"))
            .collect();
        ensure!(
            markers == ["CLIMB UEFI REACHED", expected],
            "incorrect UEFI control path: {markers:?}"
        );
        return Ok(None);
    }
    ensure!(
        log.contains("Linux version 7.2.12-climb-guest "),
        "guest kernel mismatch"
    );
    one(&lines, "reboot: Power down")?;
    one(&lines, "TAP version 13")?;
    one(&lines, "ok 1 climb_page_size")?;
    let plans: Vec<_> = lines
        .iter()
        .copied()
        .filter(|s| s.starts_with("1.."))
        .collect();
    let ktap = lines.iter().filter(|&&s| s == "KTAP version 1").count();
    if b.task == Task::Missing {
        ensure!(plans == ["1..0", "1..2"], "incorrect absence control");
        one(&lines, "1..0")?;
        one(&lines, "ok 2 climb_discard_page")?;
        one(&lines, "CLIMB CLEAN")?;
        one(&lines, "KTAP version 1")?;
        ensure!(
            !lines.contains(&"ok 1 climb_page")
                && !log.contains("# Subtest:")
                && !log.contains("CLIMB CHECK")
                && !log.contains("CLIMB PAIR")
                && !log.contains("not ok"),
            "missing suite control unexpectedly ran"
        );
        return Ok(None);
    }
    ensure!(
        ktap == 2 && plans == ["1..1", "1..2", "1..2"],
        "incomplete test plans"
    );
    for marker in [
        "# Subtest: climb_page",
        "ok 1 validate_page",
        "ok 2 compare_page",
        "ok 1 climb_page",
        "# Totals: pass:2 fail:0 skip:0 total:2",
    ] {
        one(&lines, marker)?;
    }
    one(
        &lines,
        &format!("CLIMB CHECK {} {} 16384 2049", b.plan, b.seed),
    )?;
    ensure!(
        lines
            .iter()
            .filter(|s| s.starts_with("CLIMB CHECK"))
            .count()
            == 1,
        "multiple checks"
    );
    if b.task == Task::Failing {
        one(&lines, "not ok 2 climb_discard_page")?;
        one(&lines, "CLIMB FAIL")?;
        ensure!(
            !log.contains("CLIMB CLEAN") && log.matches("not ok").count() == 1,
            "unexpected failure"
        );
        return Ok(None);
    }
    for marker in [
        "ok 2 climb_discard_page",
        "# Totals: pass:2 fail:0 xfail:0 xpass:0 skip:0 error:0",
        "CLIMB CLEAN",
    ] {
        one(&lines, marker)?;
    }
    ensure!(
        !log.contains("not ok") && !log.contains("CLIMB FAIL") && !log.contains("# SKIP"),
        "failed or skipped test"
    );
    let mut gains = [[0i64; 8]; 5];
    let mut count = 0;
    for row in lines.iter().filter_map(|l| l.strip_prefix("CLIMB PAIR ")) {
        let v: Vec<u64> = row
            .split_whitespace()
            .map(str::parse)
            .collect::<Result<_, _>>()?;
        ensure!(
            v.len() == 6
                && count < 40
                && v[0] == count / 8
                && v[1] == count % 8
                && v[2..].iter().all(|x| (1..=10_000_000_000).contains(x)),
            "unexpected timing row"
        );
        let mut a = v[2] + v[5];
        let mut c = v[3] + v[4];
        if count % 2 == 1 {
            std::mem::swap(&mut a, &mut c)
        }
        gains[count as usize / 8][count as usize % 8] = 10000 - (10000 * c / a) as i64;
        count += 1;
    }
    ensure!(count == 40, "incomplete timing record");
    let wins = gains[0].iter().filter(|v| **v > 0).count();
    Ok(Some(ResultSet {
        wins,
        gains: gains.map(|mut row| {
            row.sort();
            (row[3] + row[4]) / 2
        }),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn boot(task: Task) -> Boot {
        Boot {
            task,
            cpu: 0,
            plan: 1,
            seed: 2,
        }
    }
    #[test]
    fn control_reaches_same_path() {
        let path = "CLIMB UEFI REACHED\nCLIMB UEFI CONTROL\n";
        assert!(evaluate(&boot(Task::Control), path).is_ok());
        for bad in [
            "",
            "CLIMB UEFI CONTROL",
            path,
            "CLIMB UEFI REACHED\nCLIMB UEFI PASS\nCLIMB UEFI CONTROL",
        ] {
            assert!(evaluate(&boot(Task::Firmware), bad).is_err());
        }
    }
    #[test]
    fn timing_coverage() {
        let mut log="Linux version 7.2.12-climb-guest test\nKTAP version 1\n1..1\nKTAP version 1\n# Subtest: climb_page\n1..2\nCLIMB CHECK 1 2 16384 2049\nok 1 validate_page\n".to_string();
        for i in 0..40 {
            let ns = if i % 2 == 0 {
                "100 90 90 100"
            } else {
                "90 100 100 90"
            };
            log.push_str(&format!("CLIMB PAIR {} {} {ns}\n", i / 8, i % 8));
        }
        log.push_str("ok 2 compare_page\n# Totals: pass:2 fail:0 skip:0 total:2\nok 1 climb_page\nTAP version 13\n1..2\nok 1 climb_page_size\nok 2 climb_discard_page\n# Totals: pass:2 fail:0 xfail:0 xpass:0 skip:0 error:0\nCLIMB CLEAN\nreboot: Power down\n");
        let b = boot(Task::Kernel);
        let r = evaluate(&b, &log).unwrap().unwrap();
        assert!(r.passes());
        assert_eq!(r.gains, [1000; 5]);
        for bad in [
            log.replace("ok 1 validate_page", ""),
            log.replace("PAIR 1 0", "PAIR 0 0"),
            log.replace("90 100", "0 100"),
            log.replace("CLIMB CLEAN", "CLIMB CLEAN\nCLIMB CLEAN"),
            log.replace("ok 2 compare_page", "ok 2 compare_page # SKIP"),
            format!("{log}Kernel panic"),
        ] {
            assert!(evaluate(&b, &bad).is_err());
        }
    }
}
