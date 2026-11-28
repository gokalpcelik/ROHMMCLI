//! Segmentation of the state path into ROH and BED output (`Output.java`).

use std::fmt::Write as _;
use std::fs::OpenOptions;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::compat::format_double;
use crate::viterbi::Decoded;

#[derive(Debug, Clone, Copy, Default)]
pub struct Thresholds {
    pub min_length: i32,
    pub min_sites: i32,
    pub min_quality: f64,
}

/// BED lines for the ROH segments of one sample on one contig.
///
/// Coordinates are the 1-based positions of the first and last site.
pub fn segments(
    contig: &str,
    positions: &[i32],
    decoded: &Decoded,
    thresholds: Thresholds,
) -> String {
    let mut out = String::new();
    let Some(&first) = positions.first() else {
        return out;
    };
    let mut start = first;
    let mut end = start;
    let mut status = decoded.path[0];
    let mut quality_sum = 0.0;
    let mut count: i32 = 0;
    if status == 0 {
        quality_sum += decoded.posterior[0][0];
        count += 1;
    }

    let emit = |out: &mut String, start: i32, end: i32, quality_sum: f64, count: i32| {
        let quality = quality_sum / f64::from(count);
        if end.wrapping_sub(start) >= thresholds.min_length
            && count >= thresholds.min_sites
            && quality >= thresholds.min_quality
        {
            // Writing to a String cannot fail.
            let _ = writeln!(
                out,
                "{contig}\t{start}\t{end}\tROH\t{}\t{count}",
                format_double(quality)
            );
        }
    };

    for (i, &position) in positions.iter().enumerate().skip(1) {
        let state = decoded.path[i];
        // The first site of a later segment is added here and then discarded
        // by the reset below.
        if state == 0 {
            quality_sum += decoded.posterior[i][0];
            count += 1;
        }
        if status == state {
            end = position;
        } else {
            if status == 0 {
                emit(&mut out, start, end, quality_sum, count);
            }
            quality_sum = 0.0;
            count = 0;
            start = position;
            end = start;
            status = state;
        }
    }
    if status == 0 {
        emit(&mut out, start, end, quality_sum, count);
    }
    out
}

fn bed_path(prefix: &str, sample: &str, contig: Option<&str>) -> PathBuf {
    PathBuf::from(match contig {
        Some(contig) => format!("{prefix}_{sample}-{contig}_ROH.bed"),
        None => format!("{prefix}_{sample}_ROH.bed"),
    })
}

/// Removes combined BED files left by an earlier run. Failures are ignored.
pub fn remove_former(prefix: &str, samples: &[String]) {
    for sample in samples {
        let path = bed_path(prefix, sample, None);
        if std::fs::remove_file(&path).is_err() {
            let _ = std::fs::remove_dir(&path);
        }
    }
}

/// Appends to the sample's combined file, or with `split` replaces its file
/// for this contig.
pub fn write(prefix: &str, sample: &str, contig: &str, split: bool, text: &str) -> Result<()> {
    let path = bed_path(prefix, sample, split.then_some(contig));
    write_file(&path, split, text).with_context(|| format!("cannot write {}", path.display()))
}

fn write_file(path: &Path, replace: bool, text: &str) -> std::io::Result<()> {
    let mut options = OpenOptions::new();
    if replace {
        options.write(true).truncate(true);
    } else {
        options.append(true);
    }
    options.create(true).open(path)?.write_all(text.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decoded(path: &[u8]) -> Decoded {
        Decoded {
            path: path.to_vec(),
            posterior: path.iter().map(|_| [0.5, 0.5]).collect(),
        }
    }

    #[test]
    fn reproduces_java_counting() {
        let positions = [10, 20, 30, 40, 50, 60];
        let text = segments(
            "c",
            &positions,
            &decoded(&[0, 0, 1, 0, 0, 0]),
            Thresholds::default(),
        );
        // The second segment loses its first site from the count.
        assert_eq!(text, "c\t10\t20\tROH\t0.5\t2\nc\t40\t60\tROH\t0.5\t2\n");
        // A later single-site segment has quality 0/0 and is not emitted.
        let text = segments(
            "c",
            &positions[..3],
            &decoded(&[1, 0, 1]),
            Thresholds::default(),
        );
        assert_eq!(text, "");
    }
}
