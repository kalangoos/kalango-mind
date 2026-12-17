//! What `kalango-mind` does with a command line: through the service when it answers, directly otherwise.

use crate::commands::{self, Cli, Cmd, Ctx, Output};
use crate::{lock, ClientError, Request};
use clap::Parser;
use know_core::i18n::tr;
use std::path::Path;
use std::time::{Duration, Instant};

fn fail(e: &str) -> Output {
    Output {
        ok: false,
        out: String::new(),
        err: e.to_owned(),
    }
}

/// Opens the store directly, holding the database lock (waits up to 3 s for a service that is exiting).
fn direct(cli: &Cli) -> Output {
    let db = cli.db.clone().unwrap_or_else(know_store::default_db_path);
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        match lock::try_lock(&db) {
            Ok(Some(_l)) => {
                let mut st = match know_store::Store::open(&db) {
                    Ok(s) => s,
                    Err(e) => return fail(&e.to_string()),
                };
                return commands::execute(cli, &mut st, &Ctx::direct());
            }
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(100)),
            Ok(None) => {
                return fail(tr(
                    "The database is in use by another process (kalango-knowd or kalango-mind)",
                ))
            }
            Err(e) => return fail(&e.to_string()),
        }
    }
}

/// Runs one parsed command line. `--db` always goes directly; otherwise the service at `sock` is tried first.
pub fn dispatch(cli: &Cli, args: &[String], sock: Option<&Path>) -> Output {
    if cli.db.is_some() {
        return direct(cli);
    }
    let Some(sock) = sock else {
        return direct(cli);
    };
    let req = Request {
        args: args.to_vec(),
        agent: None,
    };
    match crate::request(sock, &req, Duration::from_secs(600)) {
        Ok(o) => o,
        Err(ClientError::NotRunning) => direct(cli),
        Err(e) => fail(&e.to_string()),
    }
}

fn parse(args: &[String]) -> Result<Cli, Output> {
    Cli::try_parse_from(std::iter::once("kalango-mind".to_owned()).chain(args.iter().cloned()))
        .map_err(|e| Output {
            ok: !e.use_stderr(),
            out: if e.use_stderr() {
                String::new()
            } else {
                e.to_string()
            },
            err: if e.use_stderr() {
                e.to_string()
            } else {
                String::new()
            },
        })
}

/// The whole command line flow. Forgetting without `--yes` shows what goes (`--preview`) and asks `confirm` in a
/// terminal (`interactive`) before running it with `--yes`. That prompt is a convenience against mistakes, not a
/// proof of a person: nothing that confirms knowledge depends on it (see [`crate::confirm`]).
pub fn run(
    args: &[String],
    interactive: bool,
    sock: Option<&Path>,
    confirm: impl FnOnce(&str) -> bool,
) -> Output {
    let cli = match parse(args) {
        Ok(c) => c,
        Err(o) => return o,
    };
    if let Cmd::Forget {
        yes: false,
        preview: false,
        ..
    } = &cli.cmd
    {
        if !interactive {
            return fail(tr(
                "Forgetting asks for confirmation in a terminal (or --yes)",
            ));
        }
        let with = |flag: &str| -> Vec<String> {
            let mut v = args.to_vec();
            v.push(flag.into());
            v
        };
        let p = with("--preview");
        let preview = match parse(&p) {
            Ok(c) => dispatch(&c, &p, sock),
            Err(o) => return o,
        };
        if !preview.ok {
            return preview;
        }
        if !confirm(&preview.out) {
            return fail(tr("Nothing was forgotten"));
        }
        let y = with("--yes");
        return match parse(&y) {
            Ok(c) => dispatch(&c, &y, sock),
            Err(o) => o,
        };
    }
    dispatch(&cli, args, sock)
}

/// `confirmar` without `--token`, wherever the global flags (`--json`, `--db X`) are: the token comes on stdin.
pub fn wants_token_from_stdin(args: &[String]) -> bool {
    matches!(
        parse(args),
        Ok(Cli {
            cmd: Cmd::Confirmar { token: None, .. },
            ..
        })
    )
}
