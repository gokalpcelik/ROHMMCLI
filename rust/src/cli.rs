//! Command line parsing that behaves like Apache commons-cli 1.4's
//! `DefaultParser` with the option set of `OverSeer.parseCommands`.

use crate::compat;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Opt {
    Hmm,
    VariantFile,
    KnownSites,
    OutputPrefix,
    Contigs,
    AfTag,
    DefaultMafOnly,
    Help,
    Split,
    DefaultMaf,
    SpikeIn,
    SkipIndels,
    UserGt,
    ErrorRate,
    AllelicBalance,
    Depth,
    SampleNames,
    SampleList,
    MinRohLength,
    MinSiteCount,
    IncludeUnknowns,
    SkipZeroAf,
    MinQual,
    LogLevel,
}

struct Spec {
    opt: Opt,
    short: &'static str,
    long: Option<&'static str>,
    has_arg: bool,
    required: bool,
    help: &'static str,
}

const fn spec(
    opt: Opt,
    short: &'static str,
    long: Option<&'static str>,
    has_arg: bool,
    help: &'static str,
) -> Spec {
    Spec {
        opt,
        short,
        long,
        has_arg,
        required: matches!(opt, Opt::Hmm | Opt::OutputPrefix),
        help,
    }
}

#[rustfmt::skip]
const SPECS: &[Spec] = &[
    spec(Opt::Hmm, "hmm", Some("hmm-file"), true, "HMM model: MODELHW, AFM, MODELX, ADM or a model file. REQUIRED"),
    spec(Opt::VariantFile, "V", Some("Variant-File"), true, "Variant file input for analysis (.vcf or .vcf.gz). REQUIRED"),
    spec(Opt::KnownSites, "G", Some("Known-Sites"), true, "Path to known sites file (VCF or BED). NOT REQUIRED"),
    spec(Opt::OutputPrefix, "O", Some("Output-File-Prefix"), true, "Output file prefix for bed files. REQUIRED"),
    spec(Opt::Contigs, "C", Some("Contig-String"), true, "Comma-separated contigs such as chr1,chr2, or GRCh37, hg19, hg38, GRCh38"),
    spec(Opt::AfTag, "AF", Some("AF-Tag"), true, "Allele frequency INFO tag. Otherwise calculated from the samples' genotypes."),
    spec(Opt::DefaultMafOnly, "DefaultMAF", None, false, "Disable AF calculation and use the default MAF in HW models"),
    spec(Opt::Help, "help", None, false, "Display this text..."),
    spec(Opt::Split, "split", None, false, "Split BED file per contig"),
    spec(Opt::DefaultMaf, "D", None, true, "Default MAF for sites missing MAF. Default 0.4"),
    spec(Opt::SpikeIn, "F", Some("spike-in"), false, "Spike in known sites as HOMREF even if they are not called"),
    spec(Opt::SkipIndels, "S", Some("skip-indels"), false, "Skip indels and use SNPs only"),
    spec(Opt::UserGt, "GT", None, true, "Use the empirical error rate only for all sites. 30 is recommended."),
    spec(Opt::ErrorRate, "ER", Some("error-rate"), true, "Phred scaled genotyping error rate. 30 is recommended (equals 1e-3)."),
    spec(Opt::AllelicBalance, "AD", None, true, "Allelic balance threshold to decide genotype. 0.2 is recommended."),
    spec(Opt::Depth, "DT", None, true, "Depth threshold to decide true calls. 10 is recommended."),
    spec(Opt::SampleNames, "SN", Some("sample-name"), true, "Comma-separated sample names from the VCF file"),
    spec(Opt::SampleList, "SL", Some("sample-list"), true, "File with one sample name per line"),
    spec(Opt::MinRohLength, "MRL", Some("minimum-roh-length"), true, "Minimum length to report a region as ROH. Default 0"),
    spec(Opt::MinSiteCount, "MSC", Some("minimum-site-count"), true, "Minimum number of sites to report a region as ROH. Default 0"),
    spec(Opt::IncludeUnknowns, "IncludeUnknowns", None, false, "Include unknown sites when known sites are given"),
    spec(Opt::SkipZeroAf, "SZ", Some("skip-zeroaf"), false, "Skip sites with zero allele frequency in the selected samples. Spike-in takes precedence."),
    spec(Opt::MinQual, "Q", Some("min-qual"), true, "Minimum ROH quality to emit"),
    spec(Opt::LogLevel, "LL", Some("log-level"), true, "Accepted for compatibility; ignored"),
];

#[derive(Debug, PartialEq, Eq)]
pub enum ParseError {
    MissingOption,
    MissingArgument(String),
    Unrecognized(String),
    Ambiguous(String),
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::MissingOption => write!(f, "Required options are missing"),
            Self::MissingArgument(o) => write!(f, "Option parameter missing: {o}"),
            Self::Unrecognized(t) => write!(f, "Unrecognized option: {t}"),
            Self::Ambiguous(t) => write!(f, "Ambiguous option: {t}"),
        }
    }
}

impl std::error::Error for ParseError {}

/// Parsed options in the order given. A repeated option keeps its first value.
#[derive(Debug, Default)]
pub struct CommandLine {
    entries: Vec<(Opt, Option<String>)>,
}

impl CommandLine {
    pub fn has(&self, opt: Opt) -> bool {
        self.entries.iter().any(|(o, _)| *o == opt)
    }

    pub fn value(&self, opt: Opt) -> Option<&str> {
        self.entries
            .iter()
            .filter(|(o, _)| *o == opt)
            .find_map(|(_, v)| v.as_deref())
    }
}

fn strip_hyphens(s: &str) -> &str {
    s.strip_prefix("--")
        .or_else(|| s.strip_prefix('-'))
        .unwrap_or(s)
}

// Like the lookups in commons-cli, these ignore leading hyphens in the name.

fn by_short(name: &str) -> Option<&'static Spec> {
    let name = strip_hyphens(name);
    SPECS.iter().find(|s| s.short == name)
}

fn by_long(name: &str) -> Option<&'static Spec> {
    let name = strip_hyphens(name);
    SPECS.iter().find(|s| s.long == Some(name))
}

fn by_any(name: &str) -> Option<&'static Spec> {
    by_short(name).or_else(|| by_long(name))
}

/// An exact long name, or else every long name starting with the text.
fn matching_long(token: &str) -> Vec<&'static Spec> {
    let name = strip_hyphens(token);
    if let Some(s) = SPECS.iter().find(|s| s.long == Some(name)) {
        return vec![s];
    }
    SPECS
        .iter()
        .filter(|s| s.long.is_some_and(|l| l.starts_with(name)))
        .collect()
}

/// A long option name starting the token, at least two bytes long and at least
/// two shorter than the token, with its length. The longest wins.
fn long_prefix(token: &str) -> Option<(&'static Spec, usize)> {
    let t = strip_hyphens(token);
    (2..=t.len().saturating_sub(2))
        .rev()
        .filter(|&i| t.is_char_boundary(i))
        .find_map(|i| by_long(&t[..i]).map(|s| (s, i)))
}

fn is_long_option(token: &str) -> bool {
    if !token.starts_with('-') || token.len() == 1 {
        return false;
    }
    let name = token.split_once('=').map_or(token, |(n, _)| n);
    !matching_long(name).is_empty() || (long_prefix(token).is_some() && !token.starts_with("--"))
}

fn is_short_option(token: &str) -> bool {
    if !token.starts_with('-') || token.len() == 1 {
        return false;
    }
    let name = token[1..].split_once('=').map_or(&token[1..], |(n, _)| n);
    by_short(name).is_some()
        || name
            .chars()
            .next()
            .is_some_and(|c| by_short(c.encode_utf8(&mut [0; 4])).is_some())
}

/// Whether a token can be consumed as the value of the preceding option.
fn is_argument(token: &str) -> bool {
    !(is_long_option(token) || is_short_option(token)) || compat::parse_double(token).is_some()
}

fn strip_quotes(s: &str) -> &str {
    if s.len() > 1 && s.starts_with('"') && s.ends_with('"') && !s[1..s.len() - 1].contains('"') {
        &s[1..s.len() - 1]
    } else {
        s
    }
}

#[derive(Default)]
struct Parser {
    entries: Vec<(Opt, Option<String>)>,
    /// Index of an entry that still waits for its value.
    pending: Option<(usize, &'static str)>,
}

impl Parser {
    fn check_pending(&self) -> Result<(), ParseError> {
        match self.pending {
            Some((_, name)) => Err(ParseError::MissingArgument(name.into())),
            None => Ok(()),
        }
    }

    fn option(&mut self, spec: &'static Spec) -> Result<(), ParseError> {
        self.check_pending()?;
        self.entries.push((spec.opt, None));
        self.pending = spec.has_arg.then(|| (self.entries.len() - 1, spec.short));
        Ok(())
    }

    fn give_value(&mut self, value: &str) {
        if let Some((index, _)) = self.pending.take() {
            self.entries[index].1 = Some(value.to_string());
        }
    }

    fn option_with_value(&mut self, spec: &'static Spec, value: &str) -> Result<(), ParseError> {
        self.option(spec)?;
        self.give_value(value);
        Ok(())
    }

    /// Stray words are ignored, but unknown options are errors.
    fn unknown(token: &str) -> Result<(), ParseError> {
        if token.starts_with('-') && token.len() > 1 {
            Err(ParseError::Unrecognized(token.into()))
        } else {
            Ok(())
        }
    }

    fn only_match(token: &str, name: &str) -> Result<Option<&'static Spec>, ParseError> {
        match matching_long(name).as_slice() {
            [] => Self::unknown(token).map(|()| None),
            [one] => Ok(Some(one)),
            _ => Err(ParseError::Ambiguous(name.into())),
        }
    }

    fn long(&mut self, token: &str) -> Result<(), ParseError> {
        match token.split_once('=') {
            None => {
                if let Some(s) = Self::only_match(token, token)? {
                    self.option(s)?;
                }
            }
            Some((name, value)) => {
                if let Some(s) = Self::only_match(token, name)? {
                    if s.has_arg {
                        self.option_with_value(s, value)?;
                    } else {
                        Self::unknown(token)?;
                    }
                }
            }
        }
        Ok(())
    }

    fn short_or_long(&mut self, token: &str) -> Result<(), ParseError> {
        let t = strip_hyphens(token);
        if t.chars().count() == 1 {
            return match by_short(t) {
                Some(s) => self.option(s),
                None => Self::unknown(token),
            };
        }
        match t.split_once('=') {
            None => {
                if let Some(s) = by_short(t) {
                    self.option(s)
                } else if !matching_long(t).is_empty() {
                    self.long(token)
                } else if let Some((s, length)) = long_prefix(t).filter(|(s, _)| s.has_arg) {
                    self.option_with_value(s, &t[length..])
                } else {
                    self.concatenated(token)
                }
            }
            Some((name, value)) => {
                if name.chars().count() == 1 {
                    match by_any(name).filter(|s| s.has_arg) {
                        Some(s) => self.option_with_value(s, value),
                        None => Self::unknown(token),
                    }
                } else {
                    self.long(token)
                }
            }
        }
    }

    /// `-V<value>` and clusters of one-letter flags such as `-FS`.
    fn concatenated(&mut self, token: &str) -> Result<(), ParseError> {
        for (i, c) in token.char_indices().skip(1) {
            let mut buffer = [0; 4];
            let name: &str = c.encode_utf8(&mut buffer);
            let Some(s) = by_any(name) else {
                return Self::unknown(token);
            };
            self.option(s)?;
            let rest = &token[i + c.len_utf8()..];
            if self.pending.is_some() && !rest.is_empty() {
                self.give_value(rest);
                break;
            }
        }
        Ok(())
    }
}

pub fn parse<S: AsRef<str>>(args: &[S]) -> Result<CommandLine, ParseError> {
    let mut parser = Parser::default();
    let mut skip = false;
    for token in args.iter().map(AsRef::as_ref) {
        if skip {
        } else if token == "--" {
            skip = true;
        } else if parser.pending.is_some() && is_argument(token) {
            parser.give_value(strip_quotes(token));
        } else if token.starts_with("--") {
            parser.long(token)?;
        } else if token.starts_with('-') && token != "-" {
            parser.short_or_long(token)?;
        }
    }
    parser.check_pending()?;
    let cmd = CommandLine {
        entries: parser.entries,
    };
    if SPECS.iter().any(|s| s.required && !cmd.has(s.opt)) {
        return Err(ParseError::MissingOption);
    }
    Ok(cmd)
}

pub fn usage() -> String {
    let mut out = String::from("usage: rohmmcli <params>\n");
    let mut specs: Vec<&Spec> = SPECS.iter().collect();
    specs.sort_by_key(|s| s.short.to_lowercase());
    for s in specs {
        let mut left = format!("-{}", s.short);
        if let Some(long) = s.long {
            left.push_str(&format!(",--{long}"));
        }
        if s.has_arg {
            left.push_str(" <arg>");
        }
        out.push_str(&format!("{left:<36} {}\n", s.help));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(args: &[&str]) -> CommandLine {
        let mut all = vec!["-hmm", "ADM", "-O", "out"];
        all.extend_from_slice(args);
        parse(&all).unwrap_or_else(|e| panic!("{args:?}: {e}"))
    }

    #[test]
    fn accepts_the_usual_forms() {
        let c = ok(&[
            "-V",
            "a.vcf",
            "-AD",
            "0.2",
            "--skip-indels",
            "--minimum-roh-length=5",
        ]);
        assert_eq!(c.value(Opt::VariantFile), Some("a.vcf"));
        assert_eq!(c.value(Opt::AllelicBalance), Some("0.2"));
        assert_eq!(c.value(Opt::MinRohLength), Some("5"));
        assert!(c.has(Opt::SkipIndels));
    }

    #[test]
    fn first_repeat_wins_and_negative_numbers_are_values() {
        let c = ok(&["-D", "-1", "-D", "0.3"]);
        assert_eq!(c.value(Opt::DefaultMaf), Some("-1"));
    }

    #[test]
    fn reports_errors() {
        assert_eq!(
            parse(&["-hmm", "ADM"]).unwrap_err(),
            ParseError::MissingOption
        );
        assert!(matches!(
            parse(&["-O", "o", "-hmm"]).unwrap_err(),
            ParseError::MissingArgument(_)
        ));
        assert!(matches!(
            parse(&["-nope"]).unwrap_err(),
            ParseError::Unrecognized(_)
        ));
        assert!(matches!(
            parse(&["--s"]).unwrap_err(),
            ParseError::Ambiguous(_)
        ));
    }
}
