//! ROHMMCLI: detection of runs of homozygosity with a two-state hidden Markov
//! model.

pub mod cli;
pub mod compat;
pub mod known;
pub mod log;
pub mod model;
pub mod output;
pub mod reader;
pub mod run;
pub mod sites;
pub mod vcf;
pub mod viterbi;
