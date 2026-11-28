//! Compares option parsing with the Java program. See `oracle/README.md`.

use std::io::Write;
use std::process::{Command, Stdio};

use rohmmcli::cli::{self, Opt};

const OPTS: [(&str, Opt); 24] = [
    ("hmm", Opt::Hmm),
    ("V", Opt::VariantFile),
    ("G", Opt::KnownSites),
    ("O", Opt::OutputPrefix),
    ("C", Opt::Contigs),
    ("AF", Opt::AfTag),
    ("DefaultMAF", Opt::DefaultMafOnly),
    ("help", Opt::Help),
    ("split", Opt::Split),
    ("D", Opt::DefaultMaf),
    ("F", Opt::SpikeIn),
    ("S", Opt::SkipIndels),
    ("GT", Opt::UserGt),
    ("ER", Opt::ErrorRate),
    ("AD", Opt::AllelicBalance),
    ("DT", Opt::Depth),
    ("SN", Opt::SampleNames),
    ("SL", Opt::SampleList),
    ("MRL", Opt::MinRohLength),
    ("MSC", Opt::MinSiteCount),
    ("IncludeUnknowns", Opt::IncludeUnknowns),
    ("SZ", Opt::SkipZeroAf),
    ("Q", Opt::MinQual),
    ("LL", Opt::LogLevel),
];

/// Fragments that random argument lists are assembled from.
const WORDS: &[&str] = &[
    "hmm",
    "hmm-file",
    "V",
    "Variant-File",
    "G",
    "O",
    "Output-File-Prefix",
    "C",
    "AF",
    "AF-Tag",
    "DefaultMAF",
    "Default",
    "help",
    "split",
    "D",
    "F",
    "spike-in",
    "S",
    "skip",
    "skip-indels",
    "GT",
    "ER",
    "error-rate",
    "error",
    "AD",
    "DT",
    "SN",
    "sample",
    "sample-name",
    "SL",
    "MRL",
    "min",
    "minimum-roh-length",
    "MSC",
    "IncludeUnknowns",
    "SZ",
    "skip-zeroaf",
    "Q",
    "min-qual",
    "LL",
    "log",
    "x",
    "5",
    "-3",
    "0.2",
    "1e3",
    "\"q\"",
    "a.vcf",
    "",
    " ",
    "FS",
    "SF",
    "DT5",
    "AD0.2",
    "VZ",
    "ZZ",
    "Dx",
    "inf",
    "NaN",
    "-",
    "--",
];

fn cases() -> Vec<Vec<String>> {
    let mut seed: u64 = 0x9e37_79b9_7f4a_7c15;
    let mut random = move |n: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % n as u64) as usize
    };
    let mut cases = Vec::new();
    for _ in 0..60_000 {
        let mut args: Vec<String> = Vec::new();
        if random(5) > 0 {
            args.extend(["-hmm", "ADM", "-O", "o"].map(String::from));
        }
        for _ in 0..1 + random(5) {
            let word = WORDS[random(WORDS.len())];
            let other = WORDS[random(WORDS.len())];
            let arg = match random(7) {
                0 => word.to_string(),
                1 | 2 => format!("-{word}"),
                3 => format!("--{word}"),
                4 => format!("-{word}={other}"),
                5 => format!("--{word}={other}"),
                _ => format!("-{word}{other}"),
            };
            args.push(arg);
        }
        cases.push(args);
    }
    cases
}

fn rust_result(args: &[String]) -> String {
    match cli::parse(args) {
        Err(_) => "ERR".into(),
        Ok(cmd) => {
            let mut out = String::from("OK");
            for (name, opt) in OPTS {
                if cmd.has(opt) {
                    out.push_str(&format!("\t{name}={}", cmd.value(opt).unwrap_or("null")));
                }
            }
            out
        }
    }
}

#[test]
#[ignore = "needs Java and ROHMM_JAR"]
fn parses_like_commons_cli() {
    let jar = std::env::var("ROHMM_JAR").expect("set ROHMM_JAR");
    let classes = tempfile::tempdir().unwrap();
    let source = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/oracle/CliOracle.java");
    let status = Command::new("javac")
        .args(["-nowarn", "-cp", &jar, "-d"])
        .arg(classes.path())
        .arg(source)
        .status()
        .unwrap();
    assert!(status.success());

    let cases = cases();
    let input: String = cases
        .iter()
        .map(|c| format!("{}\n", c.join("\u{1f}")))
        .collect();
    let mut child = Command::new("java")
        .arg("-cp")
        .arg(format!("{}:{jar}", classes.path().display()))
        .arg("rohmmcli.rohmm.CliOracle")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let writer = std::thread::spawn(move || stdin.write_all(input.as_bytes()));
    let output = child.wait_with_output().unwrap();
    writer.join().unwrap().unwrap();
    assert!(output.status.success());

    let java = String::from_utf8(output.stdout).unwrap();
    let java: Vec<&str> = java.split_terminator('\n').collect();
    assert_eq!(java.len(), cases.len());
    let mut differences = Vec::new();
    for (args, expected) in cases.iter().zip(java) {
        let actual = rust_result(args);
        if actual != expected {
            differences.push(format!("{args:?}\n  java: {expected}\n  rust: {actual}"));
        }
    }
    let accepted = cases.iter().filter(|c| cli::parse(c).is_ok()).count();
    println!("{} cases, {accepted} accepted", cases.len());
    assert!(
        differences.is_empty(),
        "{} differences, first ones:\n{}",
        differences.len(),
        differences[..differences.len().min(15)].join("\n")
    );
}
