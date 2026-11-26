//! `kalango-mind`: the person's command line for Kalango Mind (docs/PLANO.md §5.1).
//!
//! When `kalango-knowd` answers on its socket, the command runs there (one process owns the database); otherwise
//! the CLI opens the store itself, holding the same exclusive lock the service holds. `--db` always works directly.

use know_core::i18n::tr;
use std::io::IsTerminal;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let typed = std::io::stdin().is_terminal();
    let sock = know_daemon::socket_path();
    let o = know_daemon::client::run(&args, typed, sock.as_deref(), |summary| {
        eprint!("{summary}{} ", tr("Type 'esquecer' to confirm:"));
        let mut line = String::new();
        std::io::stdin().read_line(&mut line).is_ok() && line.trim() == "esquecer"
    });
    print!("{}", o.out);
    if !o.err.is_empty() {
        eprintln!("kalango-mind: {}", o.err.trim_end());
    }
    if o.ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
