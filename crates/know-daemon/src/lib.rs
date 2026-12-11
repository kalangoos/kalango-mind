//! `kalango-knowd`, the Kalango Mind service (docs/PLANO.md §5.2).
//!
//! - Unix socket `$XDG_RUNTIME_DIR/kalango/know.sock` (folder 0700, socket 0600), socket-activated by systemd
//!   (`dist/systemd/`) or bound by itself; exits after a time without requests and without work (10 min).
//! - Every connection is checked: the peer must be this uid (`SO_PEERCRED`) **and** live outside
//!   `kalango-agentes.slice` (its cgroup in `/proc/<pid>/cgroup`): agents and the code they run reach knowledge only
//!   through kalangod's `conhecimento.*` tools, never through the socket.
//! - One process owns the database: the service holds an exclusive lock on `mind.db.lock` while it runs; the CLI
//!   talks to the service when it answers and opens the store itself (taking the same lock) when it does not.
//! - Each vault in the database is watched (inotify) and synced in the background.
//! - Heavy work (importing, syncing, exporting, and the watchers' syncs) runs in a process of its own, holding the
//!   service's lock, in a scope `kalango-conhecimento-<pid>-<n>.scope` with the plan's limits when systemd starts the
//!   service ([`background`]).
//!
//! The protocol is one JSON line each way: [`Request`] (the CLI's arguments; nothing in it can confirm) and [`commands::Output`].
//!
//! A request may name an agent (`agent`): kalangod sends one for each `conhecimento.*` call, with the agent it
//! resolved from the kernel. Such a request runs with that agent's grant, never the person's: only `search`,
//! `show`, `central` and `propose`, inside the agent's scopes and sensitivity ceiling ([`agent_request_allowed`]).
//! Naming an agent can only narrow what a caller gets (any caller the socket accepts is already the person), so the
//! field is believed as a restriction and never as a privilege.

pub mod background;
pub mod client;
pub mod commands;
pub mod confirm;
pub mod lock;
pub mod peer;
pub mod server;
pub mod views;

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::Duration;

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Request {
    /// Arguments after the program name, as the CLI got them.
    pub args: Vec<String>,
    /// The agent this request is for (kalangod's `conhecimento.*` tools): the request runs with that agent's grant.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
}

/// An agent's id as kalangod sends it: 1 to 64 of `a-z 0-9 . _ -`, starting with a letter or digit (it becomes the
/// scope `agente:<id>`, so nothing that could read as another scope or a path), and one the cleaner leaves whole
/// (`ghp_…`, `sk-proj-…` are not): it is stored cleaned, and the agent's limit, its repeats and its quarantine are all
/// looked up by it, so an id the cleaner cuts would be held to none of them, and would look like every other such
/// agent.
pub fn valid_agent_id(id: &str) -> bool {
    let b = id.as_bytes();
    !b.is_empty()
        && b.len() <= 64
        && b[0].is_ascii_alphanumeric()
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || b"._-".contains(c))
        && know_core::privacy::redact_secrets(id).is_none()
}

/// The only commands a request that names an agent may run: reading inside its grant, the confirmed memory, and
/// proposing (which never confirms). Everything else (the queue, the quarantine, confirming, forgetting, the
/// vaults, exporting, importing, the counts and the service's own status) is the person's.
pub fn agent_request_allowed(cmd: &commands::Cmd) -> bool {
    use commands::Cmd;
    matches!(
        cmd,
        Cmd::Search { .. } | Cmd::Show { .. } | Cmd::Central { .. } | Cmd::Propose { .. }
    )
}

/// `$XDG_RUNTIME_DIR/kalango/know.sock`, or `None` without a runtime folder (then there is no service).
pub fn socket_path() -> Option<PathBuf> {
    std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|v| !v.is_empty())
        .map(|d| PathBuf::from(d).join("kalango").join("know.sock"))
}

#[derive(Debug, thiserror::Error)]
pub enum ClientError {
    /// Nobody is listening: the caller opens the store itself.
    #[error("the service is not running")]
    NotRunning,
    #[error("service: {0}")]
    Io(#[from] std::io::Error),
    #[error("service answered something that is not a response: {0}")]
    Protocol(String),
}

/// Sends one request to the service.
pub fn request(
    sock: &std::path::Path,
    req: &Request,
    timeout: Duration,
) -> Result<commands::Output, ClientError> {
    let mut s = match UnixStream::connect(sock) {
        Ok(s) => s,
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused
            ) =>
        {
            return Err(ClientError::NotRunning)
        }
        Err(e) => return Err(e.into()),
    };
    s.set_read_timeout(Some(timeout))?;
    s.set_write_timeout(Some(Duration::from_secs(10)))?;
    let mut line = serde_json::to_string(req).map_err(|e| ClientError::Protocol(e.to_string()))?;
    line.push('\n');
    s.write_all(line.as_bytes())?;
    let mut answer = String::new();
    BufReader::new(&s).read_line(&mut answer)?;
    if answer.is_empty() {
        return Err(ClientError::Protocol("empty answer".into()));
    }
    serde_json::from_str(&answer).map_err(|e| ClientError::Protocol(e.to_string()))
}
