//! Viterbi decoding and forward-backward posteriors (`HMM.java`,
//! `Viterbi.java`).
//!
//! The order of floating point operations follows the Java code, so that ties
//! and near-ties resolve the same way.

use anyhow::{Context, Result, bail};

use crate::compat::{exp, ln, max, pow};
use crate::model::{Model, Transitions};
use crate::sites::Sites;

pub const ROH: usize = 0;

/// State per site and the posterior probability of both states per site.
#[derive(Debug)]
pub struct Decoded {
    pub path: Vec<u8>,
    pub posterior: Vec<[f64; 2]>,
}

/// Probability of each Phred value from 0 to 255; index 256 means zero.
fn phred_table() -> [f64; 257] {
    let mut table = [0.0; 257];
    for (i, p) in table.iter_mut().enumerate().take(256) {
        *p = pow(10.0, -(i as f64) / 10.0);
    }
    table
}

/// Emissions derived from Hardy-Weinberg proportions.
fn hardy_weinberg(maf: f64) -> [[f64; 3]; 2] {
    [
        [1.0 - maf, 0.0, maf],
        [
            (1.0 - maf) * (1.0 - maf),
            (1.0 - maf) * maf * 2.0,
            maf * maf,
        ],
    ]
}

/// Probability of the observation at every site under each state.
fn emissions(model: &Model, sites: &Sites, sample: usize) -> Result<Vec<[f64; 2]>> {
    let table = phred_table();
    (0..sites.len())
        .map(|site| {
            let pl = sites.pl(site, sample);
            let p = |i: usize| {
                table.get(usize::from(pl[i])).copied().with_context(|| {
                    format!(
                        "likelihood outside 0..=256 at position {}",
                        sites.positions[site]
                    )
                })
            };
            let (p0, p1, p2) = (p(0)?, p(1)?, p(2)?);
            let matrix = if model.hardy_weinberg {
                hardy_weinberg(sites.allele_frequency(site))
            } else {
                model.emission
            };
            Ok(matrix.map(|e| e[0] * p0 + e[1] * p1 + e[2] * p2))
        })
        .collect()
}

/// `ln(exp(sum) + exp(term))`, ignoring a term of negative infinity or NaN.
fn log_add(sum: f64, term: f64) -> f64 {
    if term > f64::NEG_INFINITY {
        term + ln(1.0 + exp(sum - term))
    } else {
        sum
    }
}

pub fn decode(model: &Model, sites: &Sites, sample: usize) -> Result<Decoded> {
    let n = sites.len();
    if n == 0 {
        bail!("there are no sites to analyse");
    }
    let emission = emissions(model, sites, sample)?;

    // Transition matrix for the step into site `i`.
    let transition = |i: usize| -> [[f64; 2]; 2] {
        match model.transitions {
            Transitions::Fixed(matrix) => matrix,
            Transitions::Distance {
                probability,
                factor,
            } => {
                let distance = sites.positions[i].wrapping_sub(sites.positions[i - 1]);
                let change = probability * (1.0 - exp(f64::from(distance.wrapping_neg()) / factor));
                [[1.0 - change, change], [change, 1.0 - change]]
            }
        }
    };

    let mut best = vec![[0.0f64; 2]; n];
    // The forward values of the first site stay zero.
    let mut forward = vec![[0.0f64; 2]; n];
    best[0] = [0, 1].map(|s| ln(model.start[s]) + ln(emission[0][s]));

    for i in 1..n {
        let t = transition(i);
        for to in 0..2 {
            let e = ln(emission[i][to]);
            let mut sum = f64::NEG_INFINITY;
            for from in 0..2 {
                sum = log_add(sum, forward[i - 1][from] + ln(t[from][to]));
            }
            forward[i][to] = e + sum;
            best[i][to] = max(
                best[i - 1][0] + ln(t[0][to]) + e,
                best[i - 1][1] + ln(t[1][to]) + e,
            );
        }
    }

    let mut path = vec![0u8; n];
    let [last_roh, last_normal] = best[n - 1];
    path[n - 1] = u8::from(max(last_roh, last_normal) != last_roh);

    let mut backward = vec![[0.0f64; 2]; n];
    for i in (0..n - 1).rev() {
        let t = transition(i + 1);
        // Traceback: ROH if it reproduces the best score of the next state.
        let next = usize::from(path[i + 1]);
        let from_roh = best[i][ROH] + ln(t[ROH][next]) + ln(emission[i + 1][next]);
        path[i] = u8::from(best[i + 1][next] != from_roh);

        for from in 0..2 {
            let mut sum = f64::NEG_INFINITY;
            for to in 0..2 {
                sum = log_add(
                    sum,
                    backward[i + 1][to] + ln(t[from][to] * emission[i + 1][to]),
                );
            }
            backward[i][from] = sum;
        }
    }

    let [f_roh, f_normal] = forward[n - 1];
    let observed = log_add(f_roh, f_normal);
    let posterior = forward
        .iter()
        .zip(&backward)
        .map(|(f, b)| [0, 1].map(|s| exp(f[s] + b[s] - observed)))
        .collect();

    Ok(Decoded { path, posterior })
}
