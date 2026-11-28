//! Program flow (`ROHMMCLIRunner.java` and `OverSeer.java`).
//!
//! The order in which problems are detected matters: earlier output files are
//! deleted at the same point as in the Java program, and whatever was written
//! before a failure stays on disk.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use anyhow::{Context, Result, anyhow, bail};

use crate::cli::{CommandLine, Opt};
use crate::compat;
use crate::known::Known;
use crate::model::Model;
use crate::output::{self, Thresholds};
use crate::reader::{SortCheck, VcfFile};
use crate::sites::{Builder, Samples, Settings};
use crate::vcf::{self, Header, Record};
use crate::{log, viterbi};

const AUTOSOMES: u32 = 22;

fn number<T>(cmd: &CommandLine, opt: Opt, parse: fn(&str) -> Option<T>) -> Result<Option<T>> {
    cmd.value(opt)
        .map(|s| parse(s).with_context(|| format!("invalid number for {opt:?}: {s:?}")))
        .transpose()
}

pub fn settings(cmd: &CommandLine) -> Result<Settings> {
    let double = |opt| number(cmd, opt, compat::parse_double);
    let int = |opt| number(cmd, opt, compat::parse_int);
    let spike_in = cmd.has(Opt::SpikeIn);
    Ok(Settings {
        skip_indels: cmd.has(Opt::SkipIndels),
        filter_unknowns: !cmd.has(Opt::IncludeUnknowns),
        spike_in,
        skip_zero_af: cmd.has(Opt::SkipZeroAf) && !spike_in,
        allelic_balance: double(Opt::AllelicBalance)?,
        min_depth: int(Opt::Depth)?,
        // The value of -GT itself is not used.
        error_rate_only: cmd.has(Opt::UserGt),
        error_rate: int(Opt::ErrorRate)?.unwrap_or(30),
        af_tag: cmd.value(Opt::AfTag).map(str::to_string),
        default_maf: double(Opt::DefaultMaf)?.unwrap_or(0.4),
        default_maf_only: cmd.has(Opt::DefaultMafOnly),
    })
}

fn thresholds(cmd: &CommandLine) -> Result<Thresholds> {
    Ok(Thresholds {
        min_length: number(cmd, Opt::MinRohLength, compat::parse_int)?.unwrap_or(0),
        min_sites: number(cmd, Opt::MinSiteCount, compat::parse_int)?.unwrap_or(0),
        min_quality: number(cmd, Opt::MinQual, compat::parse_double)?.unwrap_or(0.0),
    })
}

/// The contigs named with `-C`.
pub fn requested_contigs(value: &str) -> Vec<String> {
    match value {
        "GRCh37" => (1..=AUTOSOMES).map(|i| i.to_string()).collect(),
        "hg19" | "hg38" | "GRCh38" => (1..=AUTOSOMES).map(|i| format!("chr{i}")).collect(),
        _ => compat::split(value, ',')
            .into_iter()
            .map(str::to_string)
            .collect(),
    }
}

fn select_samples(cmd: &CommandLine, available: &[String]) -> Result<Vec<String>> {
    if let Some(path) = cmd.value(Opt::SampleList) {
        let Ok(bytes) = std::fs::read(path) else {
            log::warning(
                "SYSTEM",
                "Sample list file not found. Selecting all available samples",
            );
            return Ok(available.to_vec());
        };
        let known: HashSet<&str> = available.iter().map(String::as_str).collect();
        return Ok(compat::lines(&String::from_utf8_lossy(&bytes))
            .into_iter()
            .filter(|l| known.contains(l))
            .map(str::to_string)
            .collect());
    }
    Ok(match cmd.value(Opt::SampleNames) {
        Some(names) => compat::split(names, ',')
            .into_iter()
            .map(str::to_string)
            .collect(),
        None => available.to_vec(),
    })
}

/// Everything needed to analyse one contig.
struct Analysis<'a> {
    settings: Settings,
    samples: Samples,
    header: &'a Header,
    model: Result<Model>,
    known: Option<Result<Known>>,
    thresholds: Result<Thresholds>,
}

/// The results of one contig: BED text for the samples that succeeded, in
/// order, followed by the failure that stopped the rest.
struct ContigResult {
    sites: Option<usize>,
    beds: Vec<String>,
    error: Option<anyhow::Error>,
}

impl ContigResult {
    fn failed(error: anyhow::Error) -> Self {
        ContigResult {
            sites: None,
            beds: Vec::new(),
            error: Some(error),
        }
    }
}

fn cloned(error: &anyhow::Error) -> anyhow::Error {
    anyhow!("{error:#}")
}

impl<'a> Analysis<'a> {
    fn builder(&self, contig: &str) -> Result<Builder<'_>> {
        let known_positions = match &self.known {
            None => Vec::new(),
            Some(Ok(known)) => known.positions(contig)?,
            Some(Err(e)) => return Err(cloned(e).context("cannot use the known sites file")),
        };
        // Without a usable model the sites are still read, as in Java.
        let hardy_weinberg = self.model.as_ref().is_ok_and(|m| m.hardy_weinberg);
        Ok(Builder::new(
            &self.settings,
            &self.samples,
            self.header,
            hardy_weinberg,
            known_positions,
        ))
    }

    fn infer(&self, contig: &str, builder: Builder<'_>) -> ContigResult {
        let sites = builder.finish();
        let mut result = ContigResult {
            sites: Some(sites.len()),
            beds: Vec::new(),
            error: None,
        };
        let model = match &self.model {
            Ok(model) => model,
            Err(e) => {
                result.error = Some(cloned(e));
                return result;
            }
        };
        for sample in 0..self.samples.names.len() {
            let bed = viterbi::decode(model, &sites, sample)
                .with_context(|| format!("contig {contig}, sample {}", self.samples.names[sample]))
                .and_then(|decoded| {
                    let thresholds = *self.thresholds.as_ref().map_err(cloned)?;
                    Ok(output::segments(
                        contig,
                        &sites.positions,
                        &decoded,
                        thresholds,
                    ))
                });
            match bed {
                Ok(bed) => result.beds.push(bed),
                Err(e) => {
                    result.error = Some(e);
                    break;
                }
            }
        }
        result
    }

    /// Analyses one contig of an indexed file.
    fn query(&self, vcf: &VcfFile, contig: &str) -> ContigResult {
        let mut builder = match self.builder(contig) {
            Ok(b) => b,
            Err(e) => return ContigResult::failed(e),
        };
        let mut error = None;
        let read = vcf.query(contig, |line| {
            error = builder.add(line).err();
            error.is_none()
        });
        match read.err().or(error) {
            Some(e) => ContigResult::failed(e),
            None => self.infer(contig, builder),
        }
    }
}

/// Checks the first record of a contig, as listing the available contigs does.
fn check_listable(line: &str, header: &Header) -> Result<()> {
    if header.samples.is_empty() {
        bail!("the VCF file has no samples");
    }
    Record::parse(line, header)?.parse_genotypes(header, &mut Vec::new())
}

/// The outcome of reading a file without an index.
struct Scan {
    results: HashMap<String, ContigResult>,
    /// Whether every contig's first record could be listed.
    listing: Result<()>,
}

/// Reads an unindexed file once, analysing each wanted contig as soon as its
/// block ends. Only the BED text is kept.
fn scan(analysis: &Analysis<'_>, vcf: &VcfFile, wanted: &HashSet<&str>) -> Result<Scan> {
    type Open<'b> = (String, Result<Builder<'b>>);
    let mut results = HashMap::new();
    let mut listing = Ok(());
    let mut order = SortCheck::default();
    let mut current: Option<Open<'_>> = None;
    let mut current_name = String::new();

    let mut close = |open: Option<Open<'_>>| {
        if let Some((contig, builder)) = open {
            let result = match builder {
                Ok(builder) => analysis.infer(&contig, builder),
                Err(e) => ContigResult::failed(e),
            };
            results.insert(contig, result);
        }
    };

    vcf.scan(|line| {
        let (contig, position) = vcf::locus(line)?;
        order.check(contig, position)?;
        if contig != current_name {
            close(current.take());
            current_name = contig.to_string();
            if wanted.contains(contig) {
                if listing.is_ok() {
                    listing = check_listable(line, analysis.header);
                }
                current = Some((contig.to_string(), analysis.builder(contig)));
            }
        }
        if let Some((_, builder)) = &mut current
            && let Ok(b) = builder
            && let Err(e) = b.add(line)
        {
            *builder = Err(e);
        }
        Ok(())
    })?;
    close(current.take());
    Ok(Scan { results, listing })
}

/// Contigs of the header that have records, for an indexed file.
fn listed_contigs(vcf: &VcfFile) -> Result<Vec<String>> {
    let mut found = Vec::new();
    for contig in &vcf.header.contigs {
        let mut first = None;
        vcf.query(contig, |line| {
            first = Some(check_listable(line, &vcf.header));
            false
        })?;
        if let Some(checked) = first {
            checked?;
            found.push(contig.clone());
        }
    }
    Ok(found)
}

pub fn run(cmd: &CommandLine) -> Result<()> {
    // Problems with the model or the known sites surface at the first contig.
    let model = Model::load(cmd.value(Opt::Hmm).unwrap_or_default());
    if let Err(e) = &model {
        log::error("SYSTEM", &format!("{e:#}"));
    }
    let settings = settings(cmd)?;

    let path = cmd
        .value(Opt::VariantFile)
        .context("no variant file was given (-V)")?;
    let vcf = VcfFile::open(Path::new(path)).context("VCF path is not set")?;

    // A path that does not exist is ignored.
    let known = cmd
        .value(Opt::KnownSites)
        .map(Path::new)
        .filter(|p| p.exists())
        .map(Known::open);

    let available = vcf.header.sorted_samples();
    let names = select_samples(cmd, &available)?;
    let analysis = Analysis {
        settings,
        samples: Samples::new(names, &vcf.header),
        header: &vcf.header,
        model,
        known,
        thresholds: thresholds(cmd),
    };
    let requested = cmd.value(Opt::Contigs).map(requested_contigs);

    // Without an index the whole file is read before any output changes, so an
    // unsorted file leaves earlier results alone.
    let scanned = if vcf.is_indexed() {
        None
    } else {
        let wanted: HashSet<&str> = requested
            .as_ref()
            .unwrap_or(&vcf.header.contigs)
            .iter()
            .map(String::as_str)
            .collect();
        Some(scan(&analysis, &vcf, &wanted)?)
    };

    let (contigs, mut scanned): (Result<Vec<String>>, _) = match scanned {
        Some(Scan { results, listing }) => {
            let contigs = match requested {
                Some(contigs) => Ok(contigs),
                None => listing.map(|()| {
                    vcf.header
                        .contigs
                        .iter()
                        .filter(|c| results.contains_key(*c))
                        .cloned()
                        .collect()
                }),
            };
            (contigs, Some(results))
        }
        None => (requested.map_or_else(|| listed_contigs(&vcf), Ok), None),
    };

    let prefix = cmd.value(Opt::OutputPrefix).unwrap_or_default();
    output::remove_former(prefix, &available);

    let contigs = contigs.and_then(|c| {
        if c.is_empty() {
            bail!("no contig in the header has any records");
        }
        // `-C ,` selects nothing, which is not an error.
        Ok(c)
    });
    let contigs = match contigs {
        Ok(c) => c,
        Err(_) if cmd.value(Opt::Contigs).is_some() => Vec::new(),
        Err(e) => return Err(e.context("cannot determine the contigs; check the VCF file")),
    };

    let split = cmd.has(Opt::Split);
    // Contigs named more than once are analysed once and written each time.
    let mut repeats: HashMap<&str, usize> = HashMap::new();
    for contig in &contigs {
        *repeats.entry(contig).or_default() += 1;
    }
    let mut kept: HashMap<&str, ContigResult> = HashMap::new();
    for contig in &contigs {
        let result = match kept.remove(contig.as_str()) {
            Some(result) => result,
            None => match &mut scanned {
                None => analysis.query(&vcf, contig),
                Some(results) => match results.remove(contig) {
                    Some(result) => result,
                    // No records, though spiked-in sites may still exist.
                    None => match analysis.builder(contig) {
                        Ok(builder) => analysis.infer(contig, builder),
                        Err(e) => ContigResult::failed(e),
                    },
                },
            },
        };
        if let Some(sites) = result.sites {
            log::info(
                "ROHMMCLIRunner",
                &format!("Size of the input dataset {sites}"),
            );
        }
        for (sample, bed) in analysis.samples.names.iter().zip(&result.beds) {
            output::write(prefix, sample, contig, split, bed)?;
        }
        if let Some(e) = result.error {
            return Err(e);
        }
        let remaining = repeats.entry(contig).or_default();
        *remaining -= 1;
        if *remaining > 0 {
            kept.insert(contig, result);
        }
    }
    log::info("ROHMMCLIRunner", "Inference complete...");
    Ok(())
}
