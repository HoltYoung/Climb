//! Self-contained, fixed-size workloads. No files, network, or user inputs.
use anyhow::{Result, ensure};
use flate2::{Compression, write::DeflateEncoder};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{hint::black_box, io::Write, time::Instant};

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Sample {
    pub interactive_ms: f64,
    pub throughput_ms: f64,
    pub package_j: Option<f64>,
    pub temperature_c: Option<f64>,
}
pub fn run(holdout: bool) -> Result<Sample> {
    let start = Instant::now();
    let mut x = 17u64;
    let mut data = vec![0u8; 2 * 1024 * 1024];
    for v in &mut data {
        x = x.wrapping_mul(6364136223846793005).wrapping_add(1);
        *v = 32 + ((x >> 32) % 64) as u8;
    }
    if holdout {
        let db = rusqlite::Connection::open_in_memory()?;
        db.execute_batch(
            "PRAGMA temp_store=MEMORY;
            CREATE TABLE samples(k INTEGER, v INTEGER);
            WITH RECURSIVE seq(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM seq WHERE i<100000)
            INSERT INTO samples SELECT i%512,(i*97)%4093 FROM seq;",
        )?;
        for _ in 0..6 {
            let n: i64 = db.query_row(
                "SELECT sum(s) FROM (SELECT k,sum(v) s FROM samples GROUP BY k ORDER BY s)",
                [],
                |r| r.get(0),
            )?;
            ensure!(n > 0, "Database check failed");
        }
    } else {
        for _ in 0..6 {
            let mut out = DeflateEncoder::new(std::io::sink(), Compression::fast());
            out.write_all(black_box(&data))?;
            out.finish()?;
        }
    }
    let interactive_ms = start.elapsed().as_secs_f64() * 1e3;
    let parallel = Instant::now();
    let threads = std::thread::available_parallelism()?.get().min(4);
    std::thread::scope(|s| {
        for n in 0..threads {
            let data = &data;
            s.spawn(move || {
                if holdout {
                    let mut a: Vec<_> = data
                        .as_chunks::<8>()
                        .0
                        .iter()
                        .map(|x| u64::from_le_bytes(*x))
                        .collect();
                    for i in 0..32 {
                        for x in &mut a {
                            *x = x.rotate_left(17).wrapping_mul(13 + i + n as u64);
                        }
                        a.sort_unstable();
                        black_box(&a);
                    }
                } else {
                    for _ in 0..180 {
                        black_box(Sha256::digest(black_box(data)));
                    }
                }
            });
        }
    });
    Ok(Sample {
        interactive_ms,
        throughput_ms: parallel.elapsed().as_secs_f64() * 1e3,
        package_j: None,
        temperature_c: None,
    })
}

pub fn energy(before: Option<u64>, after: Option<u64>, range: Option<u64>) -> Option<f64> {
    let (a, b) = (before?, after?);
    let delta = if b >= a {
        b - a
    } else {
        range?.checked_sub(a)?.checked_add(b)?
    };
    (delta > 0 && delta < 5_000_000_000).then_some(delta as f64 / 1e6)
}
