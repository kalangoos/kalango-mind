//! `kalango-knowd`: the Kalango Mind service (see the crate documentation).
//!
//! Arguments are read before anything is opened or created: `--help` and `--version` print and exit, anything else
//! is refused. With no arguments it serves.

use know_core::i18n::tr;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        None => {}
        Some("--help" | "-h") if args.len() == 1 => {
            println!(
                "kalango-knowd {}\n{}\n\n{}",
                env!("CARGO_PKG_VERSION"),
                tr("The Kalango Mind service: answers kalango-mind and kalangod on $XDG_RUNTIME_DIR/kalango/know.sock and exits when idle."),
                tr("Usage: kalango-knowd (started by kalango-knowd.socket; no arguments)")
            );
            return ExitCode::SUCCESS;
        }
        Some("--version" | "-V") if args.len() == 1 => {
            println!("kalango-knowd {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        Some(_) => {
            eprintln!(
                "kalango-knowd: {}",
                tr("unknown argument; see kalango-knowd --help")
            );
            return ExitCode::from(2);
        }
    }
    let cfg = match know_daemon::server::Config::from_env() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("kalango-knowd: {e}");
            return ExitCode::FAILURE;
        }
    };
    match know_daemon::server::serve(cfg) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("kalango-knowd: {e}");
            ExitCode::FAILURE
        }
    }
}
