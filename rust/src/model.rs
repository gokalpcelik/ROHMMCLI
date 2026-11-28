//! HMM parameter sets: the built-in models and model files (`Model.java`).
//!
//! State 0 is ROH and state 1 is normal.

use std::path::Path;

use anyhow::{Context, Result, bail};

use crate::compat;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Transitions {
    Fixed([[f64; 2]; 2]),
    /// Switching probability grows with the distance between sites.
    Distance {
        probability: f64,
        factor: f64,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Model {
    pub start: [f64; 2],
    /// Fixed emission matrix, unused when `hardy_weinberg` is set.
    pub emission: [[f64; 3]; 2],
    /// Derive emissions per site from the allele frequency.
    pub hardy_weinberg: bool,
    pub transitions: Transitions,
}

const START: [f64; 2] = [0.5, 0.5];
const TRANSITIONS: [[f64; 2]; 2] = [[0.999991, 0.000009], [0.000004, 0.999996]];
const BY_DISTANCE: Transitions = Transitions::Distance {
    probability: 0.1,
    factor: 100000.0,
};

impl Model {
    /// Resolves `-hmm`. Built-in names take precedence over files.
    pub fn load(name: &str) -> Result<Model> {
        let allele_distribution = |transitions| Model {
            start: START,
            emission: [[0.990666, 0.0, 0.009334], [0.986219, 0.007916, 0.005865]],
            hardy_weinberg: false,
            transitions,
        };
        let allele_frequency = |transitions| Model {
            start: START,
            emission: [[0.0; 3]; 2],
            hardy_weinberg: true,
            transitions,
        };
        Ok(match name {
            "MODELHW" => allele_frequency(Transitions::Fixed(TRANSITIONS)),
            "AFM" => allele_frequency(BY_DISTANCE),
            "MODELX" => allele_distribution(Transitions::Fixed(TRANSITIONS)),
            "ADM" => allele_distribution(BY_DISTANCE),
            // The GUI's custom model; without the GUI every parameter is zero.
            "CUSTOM" => Model {
                start: START,
                emission: [[0.0; 3]; 2],
                hardy_weinberg: false,
                transitions: Transitions::Fixed([[0.0; 2]; 2]),
            },
            path => {
                let bytes = std::fs::read(Path::new(path))
                    .with_context(|| format!("cannot read HMM model file {path}"))?;
                Self::parse(&String::from_utf8_lossy(&bytes))
                    .with_context(|| format!("invalid HMM model file {path}"))?
            }
        })
    }

    /// Parses the tab-separated model file format.
    pub fn parse(text: &str) -> Result<Model> {
        let lines = compat::lines(text);
        let Some((first, rest)) = lines.split_first() else {
            bail!("model file is empty");
        };
        if !first.eq_ignore_ascii_case("Model-File") {
            bail!("Model file format is not correct...");
        }

        let mut start = [0.0; 2];
        let mut emission = [[0.0; 3]; 2];
        let mut transitions = [[0.0; 2]; 2];
        let mut probability = f64::INFINITY;
        let mut factor = f64::NEG_INFINITY;
        let mut hardy_weinberg = false;
        let mut by_distance = false;

        for line in rest {
            let fields = compat::split(line, '\t');
            let Some(&key) = fields.first() else {
                bail!("model file line holds only tabs");
            };
            let text = |i: usize| -> Result<&str> {
                fields
                    .get(i)
                    .copied()
                    .with_context(|| format!("{key} is missing a value"))
            };
            let number = |i: usize| -> Result<f64> {
                let s = text(i)?;
                compat::parse_double(s).with_context(|| format!("{key}: not a number: {s:?}"))
            };
            let row = |target: &mut [f64]| -> Result<()> {
                for (i, slot) in target.iter_mut().enumerate() {
                    *slot = number(i + 1)?;
                }
                Ok(())
            };
            match key {
                "HW" => hardy_weinberg = text(1)?.eq_ignore_ascii_case("TRUE"),
                "DIST" => by_distance = text(1)?.eq_ignore_ascii_case("TRUE"),
                "START" => row(&mut start)?,
                "EMROH" => row(&mut emission[0])?,
                "EMNORM" => row(&mut emission[1])?,
                "TRANSROH" => row(&mut transitions[0])?,
                "TRANSNORM" => row(&mut transitions[1])?,
                "DEFAULTPROB" => probability = number(1)?,
                "NORMFACT" => factor = number(1)?,
                _ => {}
            }
        }

        Ok(Model {
            start,
            emission,
            hardy_weinberg,
            transitions: if by_distance {
                Transitions::Distance {
                    probability,
                    factor,
                }
            } else {
                Transitions::Fixed(transitions)
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_model_file() {
        let m = Model::parse(
            "model-file\nHW\ttrue\nSTART\t0.1\t0.9\nDIST\tTRUE\nDEFAULTPROB\t0.2\nNORMFACT\t5\n\n",
        )
        .unwrap();
        assert!(m.hardy_weinberg);
        assert_eq!(m.start, [0.1, 0.9]);
        assert_eq!(
            m.transitions,
            Transitions::Distance {
                probability: 0.2,
                factor: 5.0
            }
        );
    }

    #[test]
    fn rejects_bad_files() {
        for bad in [
            "",
            "Model\n",
            "Model-File\nSTART\t1\n",
            "Model-File\n\t\n",
            "Model-File\nHW\n",
        ] {
            assert!(Model::parse(bad).is_err(), "{bad:?}");
        }
    }
}
