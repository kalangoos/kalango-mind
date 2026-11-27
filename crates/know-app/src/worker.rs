//! The worker: one thread that owns every call to the service. The GTK thread never touches the socket, a file or
//! a heavy computation: it sends a [`Req`] and gets a [`Resp`] back through an `async-channel` read in the main loop.
//!
//! Every request carries a generation (`gen`): the screen applies only the newest answer of its kind, so a slow
//! old answer never overwrites a newer one (docs/TELAS.md §5.2). Pattern of `kalango-train-app/src/worker.rs`.

use std::sync::mpsc;

use crate::api::{self, ApiError};
use crate::daemon;
use crate::vm::Probe;

#[derive(Debug)]
pub enum Req {
    /// `status` + `stats`: the engine state and the counts.
    Probe { generation: u64 },
    /// Start `kalango-knowd` as the person's own process.
    StartEngine,
}

#[derive(Debug)]
pub enum Resp {
    Probe {
        generation: u64,
        result: Result<Probe, ApiError>,
    },
    EngineStarted(Result<(), String>),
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
                        if matches!((&req, &next), (Req::Probe { .. }, Req::Probe { .. })) {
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

fn handle(r: Req) -> Resp {
    match r {
        Req::Probe { generation } => Resp::Probe {
            generation,
            result: probe(),
        },
        Req::StartEngine => Resp::EngineStarted(daemon::start()),
    }
}
