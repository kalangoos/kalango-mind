//! `kalango-knowd`: the Kalango Mind service (see the crate documentation).

fn main() -> std::process::ExitCode {
    let cfg = match know_daemon::server::Config::from_env() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("kalango-knowd: {e}");
            return std::process::ExitCode::FAILURE;
        }
    };
    match know_daemon::server::serve(cfg) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("kalango-knowd: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}
