//! The service loop: accept, check the peer, run the command, answer; watch the vaults; exit when idle.

use crate::commands::{self, Ctx, Output};
use crate::{lock, peer, Request};
use know_store::Store;
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::Arc;
use std::time::Duration;

pub const DEFAULT_IDLE: Duration = Duration::from_secs(600);

#[derive(Clone, Debug)]
pub struct Config {
    pub db: PathBuf,
    pub socket: PathBuf,
    /// Exit after this long without requests and without background work.
    pub idle: Duration,
    /// Callers inside this cgroup slice are refused.
    pub agent_slice: String,
    pub watch_vaults: bool,
}

impl Config {
    /// From the environment: `XDG_RUNTIME_DIR`, `XDG_DATA_HOME`, `KALANGO_KNOWD_IDLE_SECS`,
    /// `KALANGO_KNOWD_AGENT_SLICE` (tests only), `KALANGO_KNOWD_WATCH=0`.
    pub fn from_env() -> Result<Config, String> {
        let socket =
            crate::socket_path().ok_or("XDG_RUNTIME_DIR is not set: no place for the socket")?;
        let idle = std::env::var("KALANGO_KNOWD_IDLE_SECS")
            .ok()
            .and_then(|v| v.parse().ok())
            .map(Duration::from_secs)
            .unwrap_or(DEFAULT_IDLE);
        Ok(Config {
            db: know_store::default_db_path(),
            socket,
            idle,
            agent_slice: std::env::var("KALANGO_KNOWD_AGENT_SLICE")
                .unwrap_or_else(|_| peer::AGENTS_SLICE.into()),
            watch_vaults: std::env::var("KALANGO_KNOWD_WATCH").as_deref() != Ok("0"),
        })
    }
}

/// The listening socket systemd passed (socket activation: `LISTEN_PID` is us, `LISTEN_FDS` is 1, fd 3). Called
/// first thing, before the service opens anything, so fd 3 can only be what the parent passed. fd 3 is adopted
/// only after it is checked, through a borrow that never closes it, to be a socket in the listening state;
/// otherwise it is left exactly as it is (it is not ours).
#[allow(unsafe_code)]
fn activated_listener() -> Option<UnixListener> {
    use std::os::fd::{BorrowedFd, FromRawFd};
    let pid: u32 = std::env::var("LISTEN_PID").ok()?.parse().ok()?;
    let fds = std::env::var("LISTEN_FDS").ok()?;
    std::env::remove_var("LISTEN_PID");
    std::env::remove_var("LISTEN_FDS");
    std::env::remove_var("LISTEN_FDNAMES");
    if pid != std::process::id() || fds != "1" {
        return None;
    }
    // SAFETY: borrow_raw only requires fd 3 to stay open while the borrow lives; the borrow is used for two
    // syscalls right here, nothing in this process closes fd 3 meanwhile (no other thread exists yet), and a
    // borrowed fd is never closed on drop. If fd 3 is not open, fstat fails with EBADF and nothing else happens.
    let fd = unsafe { BorrowedFd::borrow_raw(3) };
    let st = rustix::fs::fstat(fd).ok()?;
    let is_socket = rustix::fs::FileType::from_raw_mode(st.st_mode) == rustix::fs::FileType::Socket;
    if !is_socket || !rustix::net::sockopt::socket_acceptconn(fd).ok()? {
        return None;
    }
    // SAFETY: fd 3 is open, is a listening socket (checked above), and was handed to this process by the socket
    // activation protocol for it to own (LISTEN_PID is us, LISTEN_FDS=1, the variables are now removed so nothing
    // adopts it twice); nothing else in the process refers to it.
    Some(unsafe { UnixListener::from_raw_fd(3) })
}

fn bind(path: &Path) -> std::io::Result<UnixListener> {
    let dir = path
        .parent()
        .ok_or_else(|| std::io::Error::other("socket without a folder"))?;
    std::fs::create_dir_all(dir)?;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    if path.exists() {
        // a socket left by a service that died: nobody answers it
        if UnixStream::connect(path).is_ok() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::AddrInUse,
                "another kalango-knowd answers",
            ));
        }
        std::fs::remove_file(path)?;
    }
    let l = UnixListener::bind(path)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    Ok(l)
}

fn now_s() -> i64 {
    know_core::time::now_ns() / 1_000_000_000
}

fn answer(s: &mut UnixStream, o: &Output) {
    let mut line = serde_json::to_string(o).unwrap_or_default();
    line.push('\n');
    let _ = s.write_all(line.as_bytes());
}

fn handle(mut s: UnixStream, store: &mut Store, cfg: &Config) {
    let _ = s.set_nonblocking(false);
    let _ = s.set_read_timeout(Some(Duration::from_secs(30)));
    if let Err(e) = peer::check(&s, &cfg.agent_slice) {
        eprintln!("kalango-knowd: {e}");
        answer(
            &mut s,
            &Output {
                ok: false,
                out: String::new(),
                err: e.to_string(),
            },
        );
        return;
    }
    let mut line = String::new();
    if BufReader::new(&s).read_line(&mut line).is_err() {
        return;
    }
    let Ok(req) = serde_json::from_str::<Request>(&line) else {
        answer(
            &mut s,
            &Output {
                ok: false,
                out: String::new(),
                err: "bad request".into(),
            },
        );
        return;
    };
    let args = std::iter::once("kalango-mind".to_owned()).chain(req.args);
    let o = match <commands::Cli as clap::Parser>::try_parse_from(args) {
        Ok(cli) if cli.db.is_some() => Output {
            ok: false,
            out: String::new(),
            err: "--db opens another database directly; the service serves only its own".into(),
        },
        Ok(cli) => commands::execute(&cli, store, &Ctx { served: true }),
        Err(e) => Output {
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
        },
    };
    answer(&mut s, &o);
}

fn spawn_watchers(
    store: &Store,
    cfg: &Config,
    running: &mut HashMap<String, std::thread::JoinHandle<()>>,
    stop: &Arc<AtomicBool>,
    activity: &Arc<AtomicI64>,
) {
    if !cfg.watch_vaults {
        return;
    }
    let Ok(vaults) = store.vaults() else { return };
    let instance = store.meta("instance_id").ok().flatten().unwrap_or_default();
    for v in vaults.into_iter().filter(|v| v.mode != "leitura") {
        if running.contains_key(&v.root) || instance.is_empty() {
            continue;
        }
        let (db, stop, activity) = (cfg.db.clone(), stop.clone(), activity.clone());
        let root = PathBuf::from(&v.root);
        let mode: &'static str = match v.mode.as_str() {
            "notas_da_pessoa" => "notas_da_pessoa",
            _ => "pasta_kalango",
        };
        let inst = instance.clone();
        let h = std::thread::spawn(move || {
            let Ok(mut st) = Store::open(&db) else { return };
            let opts = know_vault::import::ImportOptions {
                scope: know_core::Scope::Personal,
                mode,
                instance_id: inst.clone(),
            };
            let r = know_vault::sync::watch_and_sync(
                &mut st,
                &root,
                &know_vault::ScanOptions::new(&inst),
                &opts,
                &stop,
                |_, r| {
                    activity.store(now_s(), Ordering::Relaxed);
                    eprintln!(
                        "kalango-knowd: {} synced ({} new, {} changed, {} removed)",
                        root.display(),
                        r.import.added,
                        r.import.changed,
                        r.import.removed
                    );
                },
            );
            if let Err(e) = r {
                eprintln!("kalango-knowd: watching {} stopped: {e}", root.display());
            }
        });
        running.insert(v.root, h);
    }
}

/// Runs the service until it has been idle for `cfg.idle`.
pub fn serve(cfg: Config) -> Result<(), String> {
    // before anything is opened: fd 3 may only be what the activator passed
    let activated = activated_listener();
    let _lock = lock::try_lock(&cfg.db)
        .map_err(|e| e.to_string())?
        .ok_or("another process is using the database (kalango-mind or kalango-knowd)")?;
    let mut store = Store::open(&cfg.db).map_err(|e| e.to_string())?;
    let (listener, bound) = match activated {
        Some(l) => (l, false),
        None => (bind(&cfg.socket).map_err(|e| e.to_string())?, true),
    };
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    let stop = Arc::new(AtomicBool::new(false));
    let activity = Arc::new(AtomicI64::new(now_s()));
    let mut watchers = HashMap::new();
    spawn_watchers(&store, &cfg, &mut watchers, &stop, &activity);
    loop {
        match listener.accept() {
            Ok((s, _)) => {
                handle(s, &mut store, &cfg);
                activity.store(now_s(), Ordering::Relaxed);
                spawn_watchers(&store, &cfg, &mut watchers, &stop, &activity);
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                if now_s() - activity.load(Ordering::Relaxed) >= cfg.idle.as_secs() as i64 {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e.to_string()),
        }
    }
    stop.store(true, Ordering::Relaxed);
    for (_, h) in watchers {
        let _ = h.join();
    }
    let _ = store.checkpoint_truncate();
    if bound {
        let _ = std::fs::remove_file(&cfg.socket);
    }
    Ok(())
}
