//! The worker: one thread that owns every call to the service. The GTK thread never touches the socket, a file or
//! a heavy computation: it sends a [`Req`] and gets a [`Resp`] back through an `async-channel` read in the main loop.
//!
//! Every request carries a generation (`gen`): the screen applies only the newest answer of its kind, so a slow
//! old answer never overwrites a newer one (docs/TELAS.md §5.2). Pattern of `kalango-train-app/src/worker.rs`.

use std::sync::mpsc;

use crate::api::{self, ApiError};
use crate::daemon;
use crate::explore::{NodeView, SearchAnswer};
use crate::first_use::{self, Scan};
use crate::forget::{ExportDone, ExportOptions, ForgetDone, PreviewAnswer, Previewed};
use crate::i18n::tr;
use crate::vm::Probe;

#[derive(Debug)]
pub enum Req {
    /// `status` + `stats`: the engine state and the counts.
    Probe { generation: u64 },
    /// Start `kalango-knowd` as the person's own process.
    StartEngine,
    /// "Ver o registro": find the engine's log (the file, or the journal written to a file).
    Log,
    /// Look at the person's folders for vaults and for the current Memory (first use).
    Scan,
    /// Run the service commands of the first-use plan, one after the other, stopping at the first failure.
    Apply { steps: Vec<Vec<String>> },
    /// `forget --preview` of a typed target. The newest generation wins on the screen.
    ForgetPreview { generation: u64, target: String },
    /// `forget --yes`: only built from a [`Previewed`] target, only by the person's click.
    ForgetConfirm {
        generation: u64,
        previewed: Previewed,
    },
    /// `search`: one page (`offset`) with the filters' switches. The newest generation wins on the screen; queued
    /// searches are coalesced to the newest.
    Search {
        generation: u64,
        query: String,
        limit: usize,
        offset: usize,
        filters: Vec<String>,
    },
    /// `show` of a node, for the inspector or the detail page (each slot has its own generation).
    Show {
        generation: u64,
        slot: Slot,
        target: String,
    },
    /// `vault export` with the person's switches.
    Export {
        generation: u64,
        options: ExportOptions,
    },
    /// A call of a page of `ui::extra` (see `extra::submit`): runs on this thread, answers with `Resp::Page`.
    Page {
        page: &'static str,
        generation: u64,
        job: Job,
    },
}

/// A closure a page hands the worker; it gets the service socket (None when there is no runtime folder).
pub struct Job(Box<dyn FnOnce(Option<std::path::PathBuf>) -> Box<dyn std::any::Any + Send> + Send>);

impl Job {
    pub fn new(
        f: impl FnOnce(Option<std::path::PathBuf>) -> Box<dyn std::any::Any + Send> + Send + 'static,
    ) -> Job {
        Job(Box::new(f))
    }
}

impl std::fmt::Debug for Job {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Job")
    }
}

/// Where a `show` answer goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    Inspector,
    Detail,
}

#[derive(Debug)]
pub enum Resp {
    Probe {
        generation: u64,
        result: Result<Probe, ApiError>,
    },
    EngineStarted(Result<(), String>),
    /// The log to open; `None`: there is none yet.
    Log(Result<crate::daemon::LogFound, String>),
    Scan(Scan),
    /// The first use's steps ran; the vault import's report when one of them was an import.
    Applied(Result<Option<crate::service::SyncReport>, String>),
    ForgetPreview {
        generation: u64,
        target: String,
        result: Result<PreviewAnswer, ApiError>,
    },
    ForgetDone {
        generation: u64,
        result: Result<ForgetDone, ApiError>,
    },
    ExportDone {
        generation: u64,
        result: Result<ExportDone, ApiError>,
    },
    Searched {
        generation: u64,
        query: String,
        result: Result<SearchAnswer, ApiError>,
    },
    Shown {
        generation: u64,
        slot: Slot,
        /// Boxed: a node with its assertions is large, and the other answers are small.
        result: Result<Box<NodeView>, ApiError>,
    },
    /// The answer of a `Req::Page`.
    Page {
        page: &'static str,
        generation: u64,
        payload: Box<dyn std::any::Any + Send>,
    },
}

pub struct Worker {
    tx: mpsc::Sender<Req>,
}

impl Worker {
    /// Starts the thread. The receiver is read by the window's main loop.
    pub fn start() -> (Worker, async_channel::Receiver<Resp>) {
        let (tx, rx) = mpsc::channel::<Req>();
        let (out, answers) = async_channel::unbounded::<Resp>();
        std::thread::Builder::new()
            .name("mind-worker".into())
            .spawn(move || {
                while let Ok(first) = rx.recv() {
                    // coalesce: when several probes are waiting only the newest is worth a round trip
                    let mut req = first;
                    while let Ok(next) = rx.try_recv() {
                        if matches!(
                            (&req, &next),
                            (Req::Probe { .. }, Req::Probe { .. })
                                | (Req::Search { .. }, Req::Search { .. })
                        ) {
                            req = next;
                        } else {
                            let r = handle(req);
                            if out.send_blocking(r).is_err() {
                                return;
                            }
                            req = next;
                        }
                    }
                    if out.send_blocking(handle(req)).is_err() {
                        return;
                    }
                }
            })
            .expect("worker thread");
        (Worker { tx }, answers)
    }

    pub fn send(&self, r: Req) {
        let _ = self.tx.send(r);
    }
}

fn probe() -> Result<Probe, ApiError> {
    let sock = daemon::socket_path().ok_or(ApiError::Off)?;
    let status = api::status(&sock)?;
    let stats = api::stats(&sock)?;
    Ok(Probe { status, stats })
}

/// Runs a call against the service socket (nobody listening is `Off`).
fn on_socket<T>(f: impl FnOnce(&std::path::Path) -> Result<T, ApiError>) -> Result<T, ApiError> {
    let sock = daemon::socket_path().ok_or(ApiError::Off)?;
    f(&sock)
}

fn handle(r: Req) -> Resp {
    match r {
        Req::Probe { generation } => Resp::Probe {
            generation,
            result: probe(),
        },
        Req::StartEngine => Resp::EngineStarted(daemon::start()),
        Req::Log => Resp::Log(daemon::log_to_show(
            &daemon::Logs::from_env(),
            daemon::JOURNAL_WAIT,
        )),
        Req::Scan => {
            let home = std::env::var_os("HOME")
                .map(std::path::PathBuf::from)
                .unwrap_or_default();
            Resp::Scan(first_use::scan(&home, &daemon::data_home()))
        }
        Req::Apply { steps } => Resp::Applied(apply(&steps)),
        Req::ForgetPreview { generation, target } => Resp::ForgetPreview {
            generation,
            result: on_socket(|s| api::forget_preview(s, &target)),
            target,
        },
        Req::ForgetConfirm {
            generation,
            previewed,
        } => Resp::ForgetDone {
            generation,
            result: on_socket(|s| api::forget_confirm(s, &previewed)),
        },
        Req::Search {
            generation,
            query,
            limit,
            offset,
            filters,
        } => Resp::Searched {
            generation,
            result: on_socket(|s| api::search_with(s, &query, limit, offset, &filters)),
            query,
        },
        Req::Show {
            generation,
            slot,
            target,
        } => Resp::Shown {
            generation,
            slot,
            result: on_socket(|s| api::show(s, &target).map(Box::new)),
        },
        Req::Export {
            generation,
            options,
        } => Resp::ExportDone {
            generation,
            result: on_socket(|s| api::export(s, &options)),
        },
        Req::Page {
            page,
            generation,
            job,
        } => Resp::Page {
            page,
            generation,
            payload: (job.0)(daemon::socket_path()),
        },
    }
}

/// Runs the plan against the engine (started first when nobody listens). Long calls: an import waits until it ends.
fn apply(steps: &[Vec<String>]) -> Result<Option<crate::service::SyncReport>, String> {
    let sock = daemon::socket_path()
        .ok_or_else(|| tr("There is no runtime folder (XDG_RUNTIME_DIR).").to_owned())?;
    apply_on(&sock, steps)
}

/// The first use's steps on `sock`, one after the other; the vault import's report (asked in JSON) comes back.
pub fn apply_on(
    sock: &std::path::Path,
    steps: &[Vec<String>],
) -> Result<Option<crate::service::SyncReport>, String> {
    let mut report = None;
    for step in steps {
        let is_import = step.first().map(String::as_str) == Some("vault")
            && step.get(1).map(String::as_str) == Some("import");
        // the import's report is read from its JSON answer (the other steps keep their plain answer)
        let args: Vec<String> = if is_import {
            std::iter::once("--json".to_owned())
                .chain(step.iter().cloned())
                .collect()
        } else {
            step.clone()
        };
        let mut a = daemon::request(sock, &args, daemon::LONG);
        if matches!(a, Err(daemon::Failure::Off)) {
            daemon::start()?;
            a = daemon::request(sock, &args, daemon::LONG);
        }
        match a {
            Ok(ans) if ans.ok => {
                // `vault import` answers with the same report as `vault sync`
                if is_import {
                    report = serde_json::from_str(&ans.out).ok();
                }
            }
            Ok(ans) => {
                return Err(crate::api::said(if ans.err.is_empty() {
                    ans.out
                } else {
                    ans.err
                }))
            }
            Err(daemon::Failure::Off) => return Err(tr("The engine is stopped.").to_owned()),
            Err(daemon::Failure::TimedOut) => {
                return Err(tr("The engine took too long to answer.").to_owned())
            }
            Err(daemon::Failure::Untrusted) => return Err(daemon::untrusted_text().to_owned()),
            Err(daemon::Failure::Broken(_)) => return Err(crate::explore::broken_text().to_owned()),
        }
    }
    Ok(report)
}
