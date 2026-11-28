//! VCF header and record parsing with the rules of htsjdk 3.0.4, limited to
//! what ROHMMCLI looks at. Anything htsjdk rejects is rejected here too.

use std::collections::{HashMap, HashSet};

use anyhow::{Context, Result, anyhow, bail};

use crate::compat;

#[derive(Debug, Default)]
pub struct Header {
    /// Sample names in file column order.
    pub samples: Vec<String>,
    /// `##contig` IDs in header order.
    pub contigs: Vec<String>,
    /// INFO IDs declared with `Type=Flag`.
    info_flags: HashSet<String>,
    /// The file is VCF 4.0, where GT is mandatory.
    requires_gt: bool,
}

/// Value of `key` inside a structured header line such as `##contig=<...>`.
fn header_field<'a>(body: &'a str, key: &str) -> Option<&'a str> {
    let body = body.strip_prefix('<')?.strip_suffix('>')?;
    let mut start = 0;
    let mut quoted = false;
    let mut escaped = false;
    for (i, c) in body.char_indices().chain([(body.len(), ',')]) {
        match c {
            _ if escaped => escaped = false,
            '\\' if quoted => escaped = true,
            '"' => quoted = !quoted,
            ',' if !quoted || i == body.len() => {
                if let Some((k, v)) = body[start..i].split_once('=')
                    && k.trim() == key
                {
                    return Some(v);
                }
                start = i + 1;
            }
            _ => {}
        }
    }
    None
}

impl Header {
    /// Parses the header lines, up to and including the `#CHROM` line.
    pub fn parse<S: AsRef<str>>(lines: &[S]) -> Result<Header> {
        let mut header = Header::default();
        let version = lines
            .first()
            .and_then(|l| l.as_ref().strip_prefix("##fileformat="))
            .context("the VCF file does not start with ##fileformat")?;
        if !matches!(version, "VCFv4.0" | "VCFv4.1" | "VCFv4.2" | "VCFv4.3") {
            bail!("{version} is not a supported version");
        }
        header.requires_gt = version == "VCFv4.0";

        let mut chrom_line = None;
        for line in lines.iter().map(AsRef::as_ref) {
            if let Some(body) = line.strip_prefix("##contig=") {
                let id = header_field(body, "ID").context("##contig line without an ID")?;
                if !header.contigs.iter().any(|c| c == id) {
                    header.contigs.push(id.to_string());
                }
            } else if let Some(body) = line.strip_prefix("##INFO=") {
                if header_field(body, "Type") == Some("Flag")
                    && let Some(id) = header_field(body, "ID")
                {
                    header.info_flags.insert(id.to_string());
                }
            } else if line.starts_with('#') && !line.starts_with("##") {
                chrom_line = Some(line);
            }
        }

        let chrom_line = chrom_line.context("the VCF file has no #CHROM header line")?;
        let columns: Vec<&str> = chrom_line[1..].split('\t').collect();
        const FIXED: [&str; 8] = ["CHROM", "POS", "ID", "REF", "ALT", "QUAL", "FILTER", "INFO"];
        if columns.len() < 8 || columns[..8] != FIXED {
            bail!("the #CHROM header line does not hold the required tab-separated columns");
        }
        if columns.len() > 8 {
            if columns[8] != "FORMAT" {
                bail!("the ninth VCF column must be FORMAT");
            }
            if columns.len() == 9 {
                bail!("the VCF header has a FORMAT column but no samples");
            }
            header.samples = columns[9..].iter().map(|s| s.to_string()).collect();
            let mut seen = HashSet::new();
            if let Some(dup) = header.samples.iter().find(|s| !seen.insert(s.as_str())) {
                bail!("duplicate sample name in VCF header: {dup}");
            }
        }
        Ok(header)
    }

    pub fn sample_index(&self) -> HashMap<&str, usize> {
        self.samples
            .iter()
            .enumerate()
            .map(|(i, s)| (s.as_str(), i))
            .collect()
    }

    /// Sample names in the order ROHMMCLI processes them.
    pub fn sorted_samples(&self) -> Vec<String> {
        let mut names = self.samples.clone();
        names.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
        names
    }
}

/// The contig and position columns, without validating the record.
pub fn locus(line: &str) -> Result<(&str, i32)> {
    let mut fields = line.splitn(3, '\t');
    let chrom = fields.next().unwrap_or_default();
    let pos = fields.next().context("VCF record has too few columns")?;
    let pos = compat::parse_int(pos)
        .ok_or_else(|| anyhow!("{pos} is not a valid start position in the VCF format"))?;
    Ok((chrom, pos))
}

/// One data line. Genotypes stay unparsed until asked for.
#[derive(Debug)]
pub struct Record<'a> {
    pub chrom: &'a str,
    pub pos: i32,
    reference: &'a str,
    /// ALT alleles, without missing (`.`) entries.
    alts: Vec<&'a str>,
    filtered: bool,
    info: &'a str,
    format: &'a str,
    /// The sample columns, absent if the line ends after FORMAT.
    genotypes: Option<&'a str>,
}

/// Brackets, dots and angle brackets mark alleles that are not plain bases.
fn is_symbolic(allele: &str) -> bool {
    let b = allele.as_bytes();
    if b.len() <= 1 {
        return false;
    }
    (b[0] == b'<' && b[b.len() - 1] == b'>')
        || allele.contains(['[', ']'])
        || b[0] == b'.'
        || b[b.len() - 1] == b'.'
}

fn is_bases(allele: &str) -> bool {
    allele
        .bytes()
        .all(|b| matches!(b.to_ascii_uppercase(), b'A' | b'C' | b'G' | b'T' | b'N'))
}

/// htsjdk's `parseVcfDouble`: Java syntax plus any spelling of inf and nan.
fn parse_vcf_double(s: &str) -> Result<f64> {
    if let Some(v) = compat::parse_double(s) {
        return Ok(v);
    }
    let (sign, body) = match s.as_bytes().first() {
        Some(b'+') => (1.0, &s[1..]),
        Some(b'-') => (-1.0, &s[1..]),
        _ => (1.0, s),
    };
    match body.to_ascii_lowercase().as_str() {
        "nan" => Ok(f64::NAN),
        "inf" | "infinity" => Ok(sign * f64::INFINITY),
        _ => bail!("not a number: {s:?}"),
    }
}

/// `None` for a missing filter, otherwise whether the filter fails.
fn parse_filter(s: &str) -> Result<Option<bool>> {
    match s {
        "." => Ok(None),
        "PASS" => Ok(Some(false)),
        "0" => bail!("0 is an invalid filter name in vcf4"),
        "" => bail!("the VCF specification requires a valid filter status"),
        _ => Ok(Some(true)),
    }
}

impl<'a> Record<'a> {
    pub fn parse(line: &'a str, header: &Header) -> Result<Record<'a>> {
        let genotyped = !header.samples.is_empty();
        let fields: Vec<&str> = line.splitn(9, '\t').collect();
        let expected = if genotyped { 9 } else { 8 };
        if fields.len() < 8 || (genotyped && fields.len() != expected) {
            bail!(
                "there aren't enough columns in a VCF record (expected {expected}, saw {})",
                fields.len()
            );
        }
        let (chrom, pos) = locus(line)?;
        if fields[2].is_empty() {
            bail!("the VCF specification requires a valid ID field");
        }
        if fields[5] != "." {
            parse_vcf_double(fields[5]).context("invalid QUAL value")?;
        }
        let filtered = parse_filter(fields[6])?.unwrap_or(false);

        let info = fields[7];
        if info.is_empty() {
            bail!("the VCF specification requires a non-empty INFO field");
        }
        if info.contains([' ', '\t']) {
            bail!("the VCF specification does not allow whitespace in the INFO field");
        }
        if info != "." && info.contains("END") {
            for entry in info.split(';') {
                if let Some(end) = entry.strip_prefix("END=") {
                    compat::parse_int(end)
                        .context("the END value in the INFO field is not valid")?;
                }
            }
        }

        let reference = fields[3];
        if reference.is_empty() || !is_bases(reference) {
            bail!("unparsable reference allele {reference:?} at {chrom}:{pos}");
        }
        let alt_field = fields[4];
        let alt_list = if alt_field.contains(',') {
            compat::split(alt_field, ',')
        } else {
            vec![alt_field]
        };
        let mut alts: Vec<&str> = Vec::with_capacity(alt_list.len());
        for alt in alt_list {
            if alt == "." {
                continue;
            }
            if alt.is_empty() || !(is_symbolic(alt) || alt == "*" || is_bases(alt)) {
                bail!("unparsable alternate allele {alt:?} at {chrom}:{pos}");
            }
            if alt.eq_ignore_ascii_case(reference)
                || alts.iter().any(|a| a.eq_ignore_ascii_case(alt))
            {
                bail!("duplicate allele {alt:?} at {chrom}:{pos}");
            }
            alts.push(alt);
        }

        let format = if genotyped { fields[8] } else { "" };
        let (format, genotypes) = match format.split_once('\t') {
            Some((format, rest)) => (format, Some(rest)),
            None => (format, None),
        };

        Ok(Record {
            chrom,
            pos,
            reference,
            alts,
            filtered,
            info,
            format,
            genotypes,
        })
    }

    pub fn is_biallelic(&self) -> bool {
        self.alts.len() == 1
    }

    /// A biallelic record with single-character REF and ALT.
    pub fn is_snp(&self) -> bool {
        self.is_biallelic()
            && self.reference.len() == 1
            && self.alts[0].len() == 1
            && !is_symbolic(self.alts[0])
    }

    pub fn is_not_filtered(&self) -> bool {
        !self.filtered
    }

    /// htsjdk's `getAttributeAsDouble`; `None` means the key is absent.
    pub fn info_double(&self, key: &str, header: &Header) -> Result<Option<f64>> {
        if self.info == "." {
            return Ok(None);
        }
        let mut found = None;
        for entry in self.info.split(';') {
            match entry.split_once('=') {
                Some((k, v)) if k == key => {
                    if v.contains(',') {
                        found = Some(None);
                    } else if !(v == "0" && header.info_flags.contains(k)) {
                        found = Some(Some(v));
                    }
                }
                None if entry == key => found = Some(None),
                _ => {}
            }
        }
        match found {
            None => Ok(None),
            Some(None) => bail!(
                "INFO {key} at {}:{} is not one number",
                self.chrom,
                self.pos
            ),
            Some(Some(v)) => parse_vcf_double(v)
                .map(Some)
                .with_context(|| format!("INFO {key} at {}:{}", self.chrom, self.pos)),
        }
    }

    /// Parses every sample's genotype, in file column order.
    pub fn parse_genotypes(&self, header: &Header, out: &mut Vec<Genotype>) -> Result<()> {
        out.clear();
        let samples = header.samples.len();
        if samples == 0 {
            return Ok(());
        }
        let keys: Vec<&str> = self.format.split(':').collect();
        let allele_count = 1 + self.alts.len();
        if header.requires_gt && !keys.contains(&"GT") {
            bail!("the GT field is required before VCF4.1");
        }
        // Extra trailing columns are ignored.
        let mut columns = self.genotypes.into_iter().flat_map(|g| g.split('\t'));
        // htsjdk ignores GL once a PL has been seen anywhere in the record.
        let mut seen_pl = false;
        let mut values: Vec<&str> = Vec::with_capacity(keys.len());
        for _ in 0..samples {
            let column = columns.next().with_context(|| {
                format!("too few genotype columns at {}:{}", self.chrom, self.pos)
            })?;
            values.clear();
            values.extend(column.split(':'));
            if values.len() > keys.len() {
                bail!(
                    "there are too many keys for a sample at {}:{}",
                    self.chrom,
                    self.pos
                );
            }
            let genotype = parse_genotype(&keys, &values, allele_count, &mut seen_pl, self)
                .with_context(|| format!("bad genotype at {}:{}", self.chrom, self.pos))?;
            out.push(genotype);
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GenotypeType {
    /// No GT value at all.
    Unavailable,
    NoCall,
    /// Some alleles called and some missing, such as `./1`.
    Mixed,
    HomRef,
    Het,
    HomVar,
}

/// Allele depths: the first two values and the length of the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AlleleDepths {
    pub first: [i32; 2],
    pub len: usize,
}

/// Phred likelihoods as htsjdk reports them, scaled so that the best genotype
/// is 0: the first three values and the length of the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Likelihoods {
    pub first: [i32; 3],
    pub len: usize,
}

impl Likelihoods {
    fn from_log10(values: &[f64]) -> Self {
        let best = values.iter().copied().fold(f64::NEG_INFINITY, compat::max);
        let mut first = [0; 3];
        for (slot, value) in first.iter_mut().zip(values) {
            let phred = -10.0 * (value - best);
            *slot = if phred.is_nan() {
                0
            } else {
                // Java's Math.round, then a narrowing cast.
                (phred.min(f64::from(i32::MAX)) + 0.5).floor() as i64 as i32
            };
        }
        Self {
            first,
            len: values.len(),
        }
    }

    /// htsjdk converts PLs to log10 likelihoods and back.
    fn from_pls(values: &[i32]) -> Self {
        let log10: Vec<f64> = values.iter().map(|&v| f64::from(v) / -10.0).collect();
        Self::from_log10(&log10)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Genotype {
    pub kind: GenotypeType,
    /// Number of copies of the first ALT allele.
    pub alt_count: u32,
    /// An `FT` value other than `PASS` or `.`.
    pub filtered: bool,
    pub depth: Option<i32>,
    pub allele_depths: Option<AlleleDepths>,
    pub likelihoods: Option<Likelihoods>,
}

impl Genotype {
    pub fn is_called(&self) -> bool {
        !matches!(self.kind, GenotypeType::NoCall | GenotypeType::Unavailable)
    }
}

/// `None` if any element is not an integer.
fn decode_ints(s: &str) -> Option<Vec<i32>> {
    s.split(',').map(compat::parse_int).collect()
}

/// PLs from a log10 likelihood (`GL`) value.
fn likelihoods_from_gl(s: &str) -> Result<Option<Likelihoods>> {
    let parts = compat::split(s, ',');
    let mut values = vec![0.0; parts.len()];
    let mut missing = 0;
    for (slot, part) in values.iter_mut().zip(&parts) {
        if *part == "." {
            missing += 1;
        } else {
            *slot = parse_vcf_double(part)?;
        }
    }
    if missing > 0 {
        if missing == values.len() {
            return Ok(None);
        }
        bail!("partial missing values for GL field");
    }
    Ok(Some(Likelihoods::from_log10(&values)))
}

fn parse_genotype(
    keys: &[&str],
    values: &[&str],
    allele_count: usize,
    seen_pl: &mut bool,
    record: &Record<'_>,
) -> Result<Genotype> {
    let mut genotype = Genotype {
        kind: GenotypeType::Unavailable,
        alt_count: 0,
        filtered: false,
        depth: None,
        allele_depths: None,
        likelihoods: None,
    };
    let mut gt_index = None;
    for (i, &key) in keys.iter().enumerate() {
        if key == "GT" {
            gt_index = Some(i);
            continue;
        }
        let Some(&value) = values.get(i) else {
            continue;
        };
        if key == "FT" {
            if let Some(failed) = parse_filter(value)? {
                genotype.filtered = failed;
            }
            continue;
        }
        if value == "." {
            continue;
        }
        match key {
            "GQ" => {
                if value != "-1" {
                    parse_vcf_double(value).context("invalid GQ value")?;
                }
            }
            "AD" => {
                genotype.allele_depths = decode_ints(value).map(|v| AlleleDepths {
                    first: [
                        v.first().copied().unwrap_or(0),
                        v.get(1).copied().unwrap_or(0),
                    ],
                    len: v.len(),
                });
            }
            "PL" => {
                genotype.likelihoods = decode_ints(value).map(|v| Likelihoods::from_pls(&v));
                *seen_pl = true;
            }
            "GL" => {
                if !*seen_pl {
                    genotype.likelihoods = likelihoods_from_gl(value)?;
                }
            }
            "DP" => {
                let depth = compat::parse_int(value).context("invalid DP value")?;
                genotype.depth = (depth != -1).then_some(depth);
            }
            _ => {}
        }
    }

    match gt_index {
        None => {}
        Some(0) => {
            let mut called = 0u32;
            let mut missing = false;
            let mut first = None;
            let mut mixed_alleles = false;
            for token in values[0].split(['/', '|', '\\']).filter(|t| !t.is_empty()) {
                if token == "." {
                    missing = true;
                    continue;
                }
                let index = compat::parse_int(token)
                    .and_then(|i| usize::try_from(i).ok())
                    .with_context(|| format!("invalid GT allele index {token:?}"))?;
                if index >= allele_count {
                    bail!(
                        "allele index {index} is not defined in REF/ALT of {}",
                        record.chrom
                    );
                }
                called += 1;
                if index == 1 {
                    genotype.alt_count += 1;
                }
                match first {
                    None => first = Some(index),
                    Some(f) => mixed_alleles |= f != index,
                }
            }
            genotype.kind = match (called, missing) {
                (0, false) => GenotypeType::Unavailable,
                (0, true) => GenotypeType::NoCall,
                (_, true) => GenotypeType::Mixed,
                _ if mixed_alleles => GenotypeType::Het,
                _ if first == Some(0) => GenotypeType::HomRef,
                _ => GenotypeType::HomVar,
            };
        }
        Some(i) => bail!("saw GT field at position {i}, but it must be first when present"),
    }
    Ok(genotype)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header() -> Header {
        Header::parse(&[
            "##fileformat=VCFv4.2",
            "##INFO=<ID=DB,Number=0,Type=Flag,Description=\"a, b\">",
            "##contig=<ID=chr2,length=10>",
            "##contig=<ID=chr1>",
            "#CHROM\tPOS\tID\tREF\tALT\tQUAL\tFILTER\tINFO\tFORMAT\tb\ta",
        ])
        .unwrap()
    }

    fn genotypes(format: &str, a: &str, b: &str) -> Result<Vec<Genotype>> {
        let h = header();
        let line = format!("chr1\t5\t.\tA\tG\t.\tPASS\t.\t{format}\t{a}\t{b}");
        let mut out = Vec::new();
        Record::parse(&line, &h)?.parse_genotypes(&h, &mut out)?;
        Ok(out)
    }

    #[test]
    fn reads_the_header() {
        let h = header();
        assert_eq!(h.contigs, ["chr2", "chr1"]);
        assert_eq!(h.samples, ["b", "a"]);
        assert_eq!(h.sorted_samples(), ["a", "b"]);
        assert!(h.info_flags.contains("DB"));
    }

    #[test]
    fn classifies_sites() {
        let h = header();
        let site = |reference: &str, alt: &str, filter: &str| {
            let line = format!("chr1\t5\t.\t{reference}\t{alt}\t.\t{filter}\t.\tGT\t0\t0");
            let r = Record::parse(&line, &h).unwrap();
            (r.is_biallelic(), r.is_snp(), r.is_not_filtered())
        };
        assert_eq!(site("A", "G", "."), (true, true, true));
        assert_eq!(site("A", "*", "PASS"), (true, true, true));
        assert_eq!(site("A", "<NON_REF>", "q10"), (true, false, false));
        assert_eq!(site("A", ".,G", "."), (true, true, true));
        assert_eq!(site("AT", "A", "."), (true, false, true));
        assert_eq!(site("A", "G,T", "."), (false, false, true));
        assert_eq!(site("A", ".", "."), (false, false, true));
    }

    #[test]
    fn classifies_genotypes() {
        use GenotypeType::*;
        for (gt, kind, alts) in [
            ("0/0", HomRef, 0),
            ("0|1", Het, 1),
            ("1/1", HomVar, 2),
            ("1", HomVar, 1),
            ("./1", Mixed, 1),
            ("./.", NoCall, 0),
            (".", NoCall, 0),
        ] {
            let g = genotypes("GT", gt, "0/0").unwrap()[0];
            assert_eq!((g.kind, g.alt_count), (kind, alts), "{gt}");
        }
        assert!(genotypes("GT", "0/2", "0/0").is_err());
        assert!(genotypes("DP:GT", "3:0/0", "3:0/0").is_err());
    }

    #[test]
    fn reads_likelihoods() {
        let g = genotypes("GT:GL", "0/1:-1,0,-2.55", "0/0:.").unwrap();
        assert_eq!(g[0].likelihoods.unwrap().first, [10, 0, 26]);
        assert!(g[1].likelihoods.is_none());
        let g = genotypes("GT:PL", "0/1:37,40,300", "0/0:-3,0,9").unwrap();
        assert_eq!(g[0].likelihoods.unwrap().first, [0, 3, 263]);
        assert_eq!(g[1].likelihoods.unwrap().first, [0, 3, 12]);
        let g = genotypes("GT:PL:AD:FT", "0/1:5,0,9:3,4:PASS", "0/1:.,.,.:x:q1").unwrap();
        assert_eq!(g[0].likelihoods.unwrap().first, [5, 0, 9]);
        assert_eq!(g[0].allele_depths.unwrap().first, [3, 4]);
        assert!(!g[0].filtered);
        assert!(g[1].likelihoods.is_none() && g[1].allele_depths.is_none() && g[1].filtered);
    }
}
