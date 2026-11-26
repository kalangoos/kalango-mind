//! `kalango-mind`: the person's command line for Kalango Mind (docs/PLANO.md §5.1).
//!
//! When `kalango-knowd` answers on its socket, the command runs there (one process owns the database); otherwise
//! the CLI opens the store itself, holding the same exclusive lock the service holds. `--db` always works directly.

use know_core::i18n::tr;
use std::io::IsTerminal;
use std::process::ExitCode;

fn main() -> ExitCode {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    // the confirmation token comes on stdin (never on the command line, where `ps` shows it)
    if args.first().map(String::as_str) == Some("confirmar")
        && !args.iter().any(|a| a.starts_with("--token"))
    {
        let mut t = String::new();
        if std::io::stdin().read_line(&mut t).is_ok() && !t.trim().is_empty() {
            args.push(format!("--token={}", t.trim()));
        }
    }
    // only for the forget prompt: a terminal is never proof of a person (see know_daemon::confirm)
    let interactive = std::io::stdin().is_terminal();
    let sock = know_daemon::socket_path();
    let o = know_daemon::client::run(&args, interactive, sock.as_deref(), |summary| {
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
