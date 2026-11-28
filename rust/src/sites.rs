//! Per-contig site selection and genotype handling (`Input.java`).

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, Result, bail};

use crate::vcf::{Genotype, GenotypeType, Header, Record};

/// Phred likelihoods of one sample at one site, as indices into the
/// probability table. `INVALID_PL` marks a value outside the table.
pub type Pl = [u16; 3];

pub const INVALID_PL: u16 = u16::MAX;

/// Used for uncalled genotypes and for sites without observations.
pub const DEFAULT_PL: Pl = [0, 255, 255];

fn pl_index(value: i32) -> u16 {
    match u16::try_from(value) {
        Ok(v) if v <= 256 => v,
        _ => INVALID_PL,
    }
}

#[derive(Debug, Clone)]
pub struct Settings {
    pub skip_indels: bool,
    /// Keep only known sites, when there are any.
    pub filter_unknowns: bool,
    pub spike_in: bool,
    pub skip_zero_af: bool,
    pub allelic_balance: Option<f64>,
    pub min_depth: Option<i32>,
    /// Ignore the file's likelihoods in favour of the error rate.
    pub error_rate_only: bool,
    pub error_rate: i32,
    pub af_tag: Option<String>,
    pub default_maf: f64,
    pub default_maf_only: bool,
}

/// The samples to analyse, in output order. Names may repeat.
#[derive(Debug)]
pub struct Samples {
    pub names: Vec<String>,
    /// The VCF column of each name, if the file has such a sample.
    columns: Vec<Option<usize>>,
    /// Columns whose alleles are counted.
    counted: Vec<bool>,
    distinct: usize,
}

impl Samples {
    pub fn new(names: Vec<String>, header: &Header) -> Samples {
        let index = header.sample_index();
        let columns: Vec<Option<usize>> = names
            .iter()
            .map(|n| index.get(n.as_str()).copied())
            .collect();
        let distinct = names.iter().collect::<BTreeSet<_>>().len();
        // An empty selection counts every sample.
        let mut counted = vec![names.is_empty(); header.samples.len()];
        for &column in columns.iter().flatten() {
            counted[column] = true;
        }
        Samples {
            names,
            columns,
            counted,
            distinct,
        }
    }
}

#[derive(Debug)]
struct Observed {
    allele_frequency: f64,
    pls: Box<[Pl]>,
}

/// The sites of one contig in position order.
#[derive(Debug)]
pub struct Sites {
    pub positions: Vec<i32>,
    /// `None` for sites without observations.
    data: Vec<Option<Observed>>,
}

impl Sites {
    pub fn len(&self) -> usize {
        self.positions.len()
    }

    pub fn is_empty(&self) -> bool {
        self.positions.is_empty()
    }

    pub fn allele_frequency(&self, site: usize) -> f64 {
        self.data[site].as_ref().map_or(0.0, |d| d.allele_frequency)
    }

    pub fn pl(&self, site: usize, sample: usize) -> Pl {
        self.data[site]
            .as_ref()
            .map_or(DEFAULT_PL, |d| d.pls[sample])
    }
}

/// Collects the sites of one contig from its records.
pub struct Builder<'a> {
    settings: &'a Settings,
    samples: &'a Samples,
    header: &'a Header,
    hardy_weinberg: bool,
    sites: BTreeMap<i32, Option<Observed>>,
    /// Known positions when they are not spiked in.
    known: BTreeSet<i32>,
    /// Whether records are restricted to known positions.
    restricted: bool,
    genotypes: Vec<Genotype>,
}

impl<'a> Builder<'a> {
    pub fn new(
        settings: &'a Settings,
        samples: &'a Samples,
        header: &'a Header,
        hardy_weinberg: bool,
        known_positions: Vec<i32>,
    ) -> Self {
        let mut sites = BTreeMap::new();
        let mut known = BTreeSet::new();
        if settings.spike_in {
            sites.extend(known_positions.into_iter().map(|p| (p, None)));
        } else {
            known.extend(known_positions);
        }
        // A contig without known sites is not filtered at all.
        let restricted = (!sites.is_empty() || !known.is_empty()) && settings.filter_unknowns;
        Builder {
            settings,
            samples,
            header,
            hardy_weinberg,
            sites,
            known,
            restricted,
            genotypes: Vec::new(),
        }
    }

    fn wants(&self, record: &Record<'_>) -> bool {
        if (self.settings.skip_indels && !record.is_snp())
            || !record.is_biallelic()
            || !record.is_not_filtered()
        {
            return false;
        }
        if !self.restricted {
            true
        } else if self.settings.spike_in {
            self.sites.contains_key(&record.pos)
        } else {
            self.known.contains(&record.pos)
        }
    }

    pub fn add(&mut self, line: &str) -> Result<()> {
        let record = Record::parse(line, self.header)?;
        if !self.wants(&record) {
            return Ok(());
        }
        record.parse_genotypes(self.header, &mut self.genotypes)?;
        let alt_copies: u32 = self
            .genotypes
            .iter()
            .zip(&self.samples.counted)
            .filter(|(g, counted)| **counted && !g.filtered)
            .map(|(g, _)| g.alt_count)
            .sum();
        if alt_copies > 0 {
            let observed = self.observe(&record)?;
            self.sites.insert(record.pos, Some(observed));
        } else if !self.settings.skip_zero_af || self.settings.spike_in {
            self.sites.insert(record.pos, None);
        }
        Ok(())
    }

    fn observe(&self, record: &Record<'_>) -> Result<Observed> {
        let settings = self.settings;
        let error = settings.error_rate;
        let hom_ref = [0, error, error].map(pl_index);
        let het = [error, 0, error].map(pl_index);
        let hom_var = [error, error, 0].map(pl_index);

        let mut pls = Vec::with_capacity(self.samples.names.len());
        // Sum of the assigned genotypes as ALT allele counts.
        let mut genotype_sum = 0.0;
        for (name, column) in self.samples.names.iter().zip(&self.samples.columns) {
            let column = column.with_context(|| format!("sample {name} is not in the VCF file"))?;
            let genotype = &self.genotypes[column];
            let deep_enough = settings.min_depth.is_none_or(|min| depth(genotype) >= min);
            if !(genotype.is_called() && deep_enough) {
                pls.push(DEFAULT_PL);
                continue;
            }
            // The file's likelihoods, unless the error rate replaces them.
            let likelihoods = |fallback: Pl| -> Result<Pl> {
                match genotype.likelihoods {
                    Some(l) if !settings.error_rate_only => {
                        if l.len < 3 {
                            bail!(
                                "sample {name} has fewer than three likelihoods at {}:{}",
                                record.chrom,
                                record.pos
                            );
                        }
                        Ok(l.first.map(|v| pl_index(v.min(255))))
                    }
                    _ => Ok(fallback),
                }
            };
            let (assigned, pl) = match genotype.kind {
                GenotypeType::Het => match settings.allelic_balance {
                    // Unbalanced calls always become homozygous ALT.
                    Some(threshold) if !is_balanced(genotype, threshold) => (2.0, hom_var),
                    _ => (1.0, likelihoods(het)?),
                },
                GenotypeType::HomVar => (2.0, likelihoods(hom_var)?),
                _ => (0.0, likelihoods(hom_ref)?),
            };
            genotype_sum += assigned;
            pls.push(pl);
        }

        let allele_frequency = if !self.hardy_weinberg {
            0.0
        } else if let Some(tag) = &settings.af_tag {
            record
                .info_double(tag, self.header)?
                .unwrap_or(settings.default_maf)
        } else if !settings.default_maf_only && self.samples.distinct >= 5 {
            genotype_sum / (self.samples.names.len() * 2) as f64
        } else {
            settings.default_maf
        };

        Ok(Observed {
            allele_frequency,
            pls: pls.into_boxed_slice(),
        })
    }

    pub fn finish(self) -> Sites {
        let (positions, data) = self.sites.into_iter().unzip();
        Sites { positions, data }
    }
}

fn depth(genotype: &Genotype) -> i32 {
    match (genotype.depth, genotype.allele_depths) {
        (Some(depth), _) => depth,
        (None, Some(ad)) if ad.len >= 2 => ad.first[0].wrapping_add(ad.first[1]),
        _ => 0,
    }
}

fn is_balanced(genotype: &Genotype, threshold: f64) -> bool {
    let Some(ad) = genotype.allele_depths.filter(|ad| ad.len >= 2) else {
        return true;
    };
    let [reference, alt] = ad.first;
    let total = f64::from(reference.wrapping_add(alt));
    // With no reads both ratios are NaN, and the call counts as balanced.
    let lowest = (f64::from(reference) / total).min(f64::from(alt) / total);
    let unbalanced = lowest < threshold;
    !unbalanced
}
