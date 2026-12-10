//! The protected click (docs/TELAS.md §6; the decision "clique protegido" of 2026-11-27): "Aprovar na memória" is
//! the only action that reads the one-time token, and only at the moment of the click.
//!
//! 1. A window that runs inside the agents' slice never approves (fails closed when the cgroup cannot be read).
//! 2. The token is read from `$XDG_RUNTIME_DIR/kalango/mind-confirm/<review>.token` the service's safe way
//!    (`know_daemon::confirm::read_token`: no symlink, this uid, closed to others, at most 64 bytes).
//! 3. It goes to the service through the socket only: never in a process argument, an environment variable, a log,
//!    a widget or a capture. The request line and the read buffer are wiped right after.
//! 4. No token (a restart emptied the runtime folder): nothing is confirmed; the screen offers `reissue`.
//!
//! The service checks the token against the hash it recorded and burns the file; nothing the app says confirms.

use std::path::{Path, PathBuf};

use crate::api::ApiError;
use crate::daemon;
use crate::i18n::tr;

/// Why a click did not confirm.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// This window runs inside the agents' slice (or its cgroup could not be read).
    AgentSlice,
    /// There is no token for this review: ask the service for a new one.
    NoToken,
    /// The token folder or file is not safe to read (a link, another owner, loose permissions, not text). The
    /// service's own wording (English, technical) is not shown.
    Unsafe,
    /// The service did not confirm (its own message) or did not answer.
    Service(ApiError),
}

impl Refusal {
    pub fn text(&self) -> String {
        match self {
            Refusal::AgentSlice => tr("This window runs among the agents: only you, outside them, can approve.").into(),
            Refusal::NoToken => {
                tr("No confirmation key: the key is kept only until the machine restarts. Ask for a new one.").into()
            }
            Refusal::Unsafe => tr(
                "The confirmation key is not in a safe place (a link, another owner or open to others), so nothing was confirmed. Ask for a new key.",
            )
            .into(),
            Refusal::Service(e) => crate::explore::error_text(e),
        }
    }
}

/// Whether a `/proc/self/cgroup` text keeps this process from approving: inside the agents' slice, or unreadable.
pub fn refused_by_cgroup(cgroup: Option<&str>) -> bool {
    match cgroup {
        Some(cg) => know_daemon::peer::in_slice(cg, know_daemon::peer::AGENTS_SLICE),
        None => true,
    }
}

/// `$XDG_RUNTIME_DIR` of the service the window talks to: the socket is `<runtime>/kalango/know.sock`.
pub fn runtime_of(sock: &Path) -> Option<PathBuf> {
    Some(sock.parent()?.parent()?.to_path_buf())
}

/// Wipes a buffer that held the token (the write is kept by `black_box`).
fn wipe(buf: &mut Vec<u8>) {
    buf.iter_mut().for_each(|b| *b = 0);
    std::hint::black_box(&buf);
    buf.clear();
}

/// Room for the whole request line: (128 + 64) bytes escaped at most 6× each, plus the fixed words.
const LINE_CAPACITY: usize = 2048;

#[derive(serde::Serialize)]
struct Line<'a> {
    args: [&'a str; 6],
}

#[derive(serde::Deserialize)]
struct Confirmed {
    id: String,
    #[serde(rename = "confirmado")]
    confirmed: bool,
}

/// The click on "Aprovar na memória" for `review`: reads the token now, sends it, wipes it. Returns the id of the
/// assertion the service confirmed.
pub fn approve(sock: &Path, review: &str) -> Result<String, Refusal> {
    let cgroup = std::fs::read_to_string("/proc/self/cgroup").ok();
    approve_as(sock, review, cgroup.as_deref())
}

/// [`approve`] with this process's cgroup text given (the tests play a window inside the agents' slice).
pub fn approve_as(sock: &Path, review: &str, cgroup: Option<&str>) -> Result<String, Refusal> {
    if refused_by_cgroup(cgroup) {
        return Err(Refusal::AgentSlice);
    }
    let runtime = runtime_of(sock).ok_or(Refusal::NoToken)?;
    let mut token = match know_daemon::confirm::read_token(&runtime, review) {
        Ok(Some(t)) => t,
        Ok(None) => return Err(Refusal::NoToken),
        Err(_) => return Err(Refusal::Unsafe),
    };
    let result = match std::str::from_utf8(&token) {
        Ok(t) if !t.is_empty() => send(sock, review, t),
        _ => Err(Refusal::Unsafe),
    };
    wipe(&mut token);
    result
}

fn send(sock: &Path, review: &str, token: &str) -> Result<String, Refusal> {
    // review ids are short (`valid_review`), the token at most 64 bytes: even escaped, the line fits the buffer, so
    // it never grows (a reallocation would leave a copy of the token that the wipe below does not reach)
    if review.len() > 128 {
        return Err(Refusal::NoToken);
    }
    let line = Line {
        args: ["--json", "confirmar", "--token", token, "--", review],
    };
    let mut bytes = Vec::with_capacity(LINE_CAPACITY);
    let written = serde_json::to_writer(&mut bytes, &line);
    bytes.push(b'\n');
    debug_assert_eq!(bytes.capacity(), LINE_CAPACITY);
    if written.is_err() {
        wipe(&mut bytes);
        return Err(Refusal::Service(ApiError::Broken(String::new())));
    }
    let answer = daemon::exchange(sock, &bytes, daemon::LONG);
    wipe(&mut bytes);
    let a = answer.map_err(|f| Refusal::Service(f.into()))?;
    if !a.ok {
        return Err(Refusal::Service(ApiError::Service(if a.err.is_empty() {
            a.out
        } else {
            a.err
        })));
    }
    let c: Confirmed = serde_json::from_str(&a.out)
        .map_err(|e| Refusal::Service(ApiError::Broken(e.to_string())))?;
    if c.confirmed {
        Ok(c.id)
    } else {
        Err(Refusal::Service(ApiError::Service(
            tr("The service did not confirm.").into(),
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_among_the_agents_or_with_an_unreadable_cgroup_never_approves() {
        let agent = "0::/user.slice/user-1000.slice/user@1000.service/kalango.slice/kalango-agentes.slice/run-u7.scope\n";
        let person = "0::/user.slice/user-1000.slice/user@1000.service/app.slice/app-os.kalango.Mind.scope\n";
        assert!(refused_by_cgroup(Some(agent)));
        assert!(!refused_by_cgroup(Some(person)));
        assert!(refused_by_cgroup(None), "fails closed");
        // and the refusal comes before anything is read or sent: no socket, no token folder here
        let r = approve_as(Path::new("/nenhum/kalango/know.sock"), "rev-1", Some(agent));
        assert_eq!(r, Err(Refusal::AgentSlice));
    }

    #[test]
    fn no_token_is_no_confirmation_and_the_screen_offers_a_new_key() {
        let d = tempfile::tempdir().unwrap();
        let sock = d.path().join("kalango").join("know.sock");
        let person = "0::/user.slice/app.slice/x.scope\n";
        assert_eq!(
            approve_as(&sock, "rev-1", Some(person)),
            Err(Refusal::NoToken)
        );
        assert!(Refusal::NoToken.text().contains("new one"));
        assert_eq!(runtime_of(&sock).as_deref(), Some(d.path()));
    }

    #[test]
    fn the_request_line_carries_the_token_only_as_a_socket_argument_and_is_wiped() {
        let line = Line {
            args: ["--json", "confirmar", "--token", "abc", "--", "rev-1"],
        };
        let mut b = serde_json::to_vec(&line).unwrap();
        // the service parses it as its own request
        let req: know_daemon::Request = serde_json::from_slice(&b).unwrap();
        assert_eq!(
            req.args,
            ["--json", "confirmar", "--token", "abc", "--", "rev-1"]
        );
        wipe(&mut b);
        assert!(b.is_empty());
    }
}
