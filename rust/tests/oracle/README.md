# Comparing against the Java program

Both tests need Java and the ROHMMCLI jar with dependencies, built from the
sources in this repository (`./build.sh`).

    ./tests/oracle/diff.py --jar ../target/ROHMM-Java8-Full-Jar/ROHMMCLI-1.0.4b-GUI.jar

`diff.py` generates random VCF, BED and model files, runs both programs with
random options and compares the BED files and whether the run failed. For each
case it also compares sites, likelihoods, states and posteriors bit for bit
(`Dump.java` and the `dump` example).

    ROHMM_JAR=/absolute/path/to.jar cargo test --test oracle_cli -- --ignored

compares command line parsing.

Java runs with `-XX:DisableIntrinsic=_dlog,_dexp,_dpow`, which makes
`Math.log`, `Math.exp` and `Math.pow` give the same bits as the Rust port.
Without that option Java uses processor-specific routines that differ in the
last bit for a small fraction of inputs. `bgzip`, `tabix` and `bcftools` must
be on the `PATH`.
