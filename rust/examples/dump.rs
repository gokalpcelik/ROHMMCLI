//! Prints what `tests/oracle/Dump.java` prints, from the Rust implementation.

use std::io::Write;
use std::path::Path;

use anyhow::{Context, Result};
use rohmmcli::cli::{self, Opt};
use rohmmcli::known::Known;
use rohmmcli::model::Model;
use rohmmcli::reader::VcfFile;
use rohmmcli::sites::{Builder, Samples};
use rohmmcli::{run, vcf, viterbi};

/// Like Java's `Double.doubleToLongBits`, which has a single NaN.
fn bits(v: f64) -> u64 {
    if v.is_nan() {
        0x7ff8_0000_0000_0000
    } else {
        v.to_bits()
    }
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cmd = cli::parse(&args)?;
    let model = Model::load(cmd.value(Opt::Hmm).context("-hmm")?)?;
    let settings = run::settings(&cmd)?;
    let file = VcfFile::open(Path::new(cmd.value(Opt::VariantFile).context("-V")?))?;
    let known = cmd
        .value(Opt::KnownSites)
        .map(Path::new)
        .filter(|p| p.exists())
        .map(Known::open)
        .transpose()?;
    // The harness only covers explicit contig lists.
    let contigs = run::requested_contigs(cmd.value(Opt::Contigs).context("-C")?);
    let names = match cmd.value(Opt::SampleNames) {
        Some(n) => n.split(',').map(str::to_string).collect(),
        None => file.header.sorted_samples(),
    };
    let samples = Samples::new(names, &file.header);

    let mut out = std::io::BufWriter::new(std::io::stdout().lock());
    for contig in &contigs {
        let positions = match &known {
            Some(k) => k.positions(contig)?,
            None => Vec::new(),
        };
        let mut builder = Builder::new(
            &settings,
            &samples,
            &file.header,
            model.hardy_weinberg,
            positions,
        );
        file.scan(|line| {
            if vcf::locus(line)?.0 == contig {
                builder.add(line)?;
            }
            Ok(())
        })?;
        let sites = builder.finish();
        writeln!(out, "contig {contig} {}", sites.len())?;
        for i in 0..sites.len() {
            write!(
                out,
                "site {} {:x}",
                sites.positions[i],
                bits(sites.allele_frequency(i))
            )?;
            for s in 0..samples.names.len() {
                let [a, b, c] = sites.pl(i, s);
                write!(out, " {a},{b},{c}")?;
            }
            writeln!(out)?;
        }
        for (s, name) in samples.names.iter().enumerate() {
            let decoded = viterbi::decode(&model, &sites, s)?;
            writeln!(out, "sample {name}")?;
            for (state, p) in decoded.path.iter().zip(&decoded.posterior) {
                writeln!(out, "{state} {:x} {:x}", bits(p[0]), bits(p[1]))?;
            }
        }
    }
    out.flush()?;
    Ok(())
}
