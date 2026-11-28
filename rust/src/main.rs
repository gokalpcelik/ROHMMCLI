use std::process::ExitCode;
use std::time::Instant;

use rohmmcli::{cli, log, run};

const BANNER: &str = r#" ______     ______     __  __     __    __     __    __   
/\  == \   /\  __ \   /\ \_\ \   /\ "-./  \   /\ "-./  \  
\ \  __<   \ \ \/\ \  \ \  __ \  \ \ \-./\ \  \ \ \-./\ \ 
 \ \_\ \_\  \ \_____\  \ \_\ \_\  \ \_\ \ \_\  \ \_\ \ \_\
  \/_/ /_/   \/_____/   \/_/\/_/   \/_/  \/_/   \/_/  \/_/"#;

fn main() -> ExitCode {
    let started = Instant::now();
    eprintln!("{BANNER}");
    log::info(
        "ROHMMCLIRunner",
        &format!("ROHMMCLI v{} Gokalp Celik...", env!("CARGO_PKG_VERSION")),
    );
    log::info(
        "SYSTEM",
        &format!(
            "Running on {} {}",
            std::env::consts::OS,
            std::env::consts::ARCH
        ),
    );

    let args: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let outcome = match cli::parse(&args) {
        Ok(cmd) => {
            let outcome = run::run(&cmd);
            if let Err(e) = &outcome {
                log::warning("ROHMMCLIRunner", "Inference interrupted due to a problem..");
                log::error("ROHMMCLIRunner", &format!("{e:#}"));
            }
            outcome.is_ok()
        }
        Err(e) => {
            log::error("SYSTEM", &e.to_string());
            eprint!("{}", cli::usage());
            false
        }
    };

    log::info(
        "SYSTEM",
        &format!(
            "Total time: {:.3} seconds.",
            started.elapsed().as_secs_f64()
        ),
    );
    if outcome {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
