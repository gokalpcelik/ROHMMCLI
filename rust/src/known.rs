//! Known-site position sets from a BED or VCF file (`-G`).

use std::collections::HashMap;
use std::path::Path;

use anyhow::{Context, Result};

use crate::compat;
use crate::reader::{LineReader, SortCheck, VcfFile};
use crate::vcf::{self, Record};

type ByContig = HashMap<String, Vec<i32>>;

pub enum Known {
    /// A file that has been read completely.
    Loaded(ByContig),
    /// An indexed VCF, read one contig at a time.
    Indexed(Box<VcfFile>),
}

/// The contig and 1-based start of a BED line, or `None` for headers and
/// lines without two columns.
fn bed_site(line: &str) -> Result<Option<(&str, i32)>> {
    if compat::trim(line).is_empty()
        || line.starts_with('#')
        || line.starts_with("track")
        || line.starts_with("browser")
    {
        return Ok(None);
    }
    // Columns are separated by one tab or by a run of spaces.
    let mut fields = Vec::with_capacity(3);
    let mut rest = Some(line);
    while let Some(text) = rest.filter(|_| fields.len() < 3) {
        match text.find(['\t', ' ']) {
            Some(i) => {
                fields.push(&text[..i]);
                rest = Some(if text[i..].starts_with('\t') {
                    &text[i + 1..]
                } else {
                    text[i..].trim_start_matches(' ')
                });
            }
            None => {
                fields.push(text);
                rest = None;
            }
        }
    }
    if fields.len() < 2 {
        return Ok(None);
    }
    let number =
        |s: &str| compat::parse_int(s).with_context(|| format!("invalid BED coordinate {s:?}"));
    let start = number(fields[1])?.wrapping_add(1);
    let end = match fields.get(2) {
        Some(s) => number(s)?,
        None => start,
    };
    Ok((end >= 1).then_some((fields[0], start)))
}

fn load_bed(path: &Path, compressed: bool) -> Result<ByContig> {
    let mut reader = LineReader::open(path, compressed)?;
    let mut sites = ByContig::new();
    while let Some(line) = reader.next_line()? {
        if let Some((contig, start)) = bed_site(&line)? {
            sites.entry(contig.to_string()).or_default().push(start);
        }
    }
    Ok(sites)
}

impl Known {
    pub fn open(path: &Path) -> Result<Known> {
        let name = path.to_string_lossy();
        if name.ends_with(".bed") || name.ends_with("bed.gz") {
            return load_bed(path, name.ends_with(".gz")).map(Known::Loaded);
        }
        let file = VcfFile::open(path)?;
        if file.is_indexed() {
            return Ok(Known::Indexed(Box::new(file)));
        }
        let mut sites = ByContig::new();
        let mut order = SortCheck::default();
        file.scan(|line| {
            // Every record is validated, whatever its filter or allele count.
            let record = Record::parse(line, &file.header)?;
            order.check(record.chrom, record.pos)?;
            sites
                .entry(record.chrom.to_string())
                .or_default()
                .push(record.pos);
            Ok(())
        })?;
        Ok(Known::Loaded(sites))
    }

    pub fn positions(&self, contig: &str) -> Result<Vec<i32>> {
        match self {
            Known::Loaded(sites) => Ok(sites.get(contig).cloned().unwrap_or_default()),
            Known::Indexed(file) => {
                let mut positions = Vec::new();
                let mut error = None;
                file.query(contig, |line| {
                    let parsed = vcf::locus(line)
                        .and_then(|_| Record::parse(line, &file.header).map(|r| r.pos));
                    match parsed {
                        Ok(p) => positions.push(p),
                        Err(e) => error = Some(e),
                    }
                    error.is_none()
                })?;
                match error {
                    Some(e) => Err(e),
                    None => Ok(positions),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_bed_lines() {
        assert_eq!(bed_site("chr1\t9\t10\tx").unwrap(), Some(("chr1", 10)));
        assert_eq!(bed_site("chr1   9 10").unwrap(), Some(("chr1", 10)));
        assert_eq!(bed_site("chr1\t9").unwrap(), Some(("chr1", 10)));
        for skipped in ["", "  ", "# c", "track x", "browser y", "chr1"] {
            assert_eq!(bed_site(skipped).unwrap(), None, "{skipped:?}");
        }
        assert!(bed_site("chr1\tx\t2").is_err());
        assert!(bed_site("chr1\t1\t").is_err());
    }
}
