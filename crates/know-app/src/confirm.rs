//! The protected click (docs/TELAS.md §6; the decision "clique protegido" of 2026-11-27): "Aprovar na memória" is
//! the only action that reads the one-time token, and only at the moment of the click.
//!
//! 1. A window that runs inside the agents' slice never approves (fails closed when the cgroup cannot be read).
//! 2. The item's own facts, asked of the service at the click (`review <id>`), go through the rule of every screen
//!    (`queue::approval`): outside content, pasted text, an item already decided, anything but a fact, or one the
//!    service does not allow is refused here, before the token folder is opened. The service refuses them again.
//! 3. The token is read from `$XDG_RUNTIME_DIR/kalango/mind-confirm/<review>.token` the service's safe way
//!    (`know_daemon::confirm::read_token`: no symlink, this uid, closed to others, at most 64 bytes).
//! 4. It goes to the service through the socket only: never in a process argument, an environment variable, a log,
//!    a widget or a capture; and only to the person's own engine outside the agents (`daemon::exchange` checks the
//!    peer before it writes). The request line and the read buffer are wiped right after.
//! 5. No token (a restart emptied the runtime folder): nothing is confirmed; the screen offers `reissue`.
//!
//! The service checks the token against the hash it recorded and burns the file; nothing the app says confirms.

use std::path::{Path, PathBuf};

use crate::api::ApiError;
use crate::daemon;
use crate::explore;
use crate::i18n::tr;
use crate::queue::{self, Gate, ReviewDetail};

/// Why a click did not confirm.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// This window runs inside the agents' slice (or its cgroup could not be read).
    AgentSlice,
    /// The item's own facts say no ([`queue::approval`]): refused before the token folder is opened. Carries the
    /// rule's reason, already in the person's language.
    Gate(String),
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
            Refusal::Gate(why) => why.clone(),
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

/// Wipes a buffer that held the token: every byte becomes 0 in place, in the same allocation (the write is kept by
/// `black_box`), and stays so until the buffer is dropped. Nothing is cleared or shrunk, so no copy is left behind.
fn wipe(buf: &mut [u8]) {
    buf.iter_mut().for_each(|b| *b = 0);
    std::hint::black_box(&buf);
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

/// What the "Approve" rule ([`queue::approval`]) looks at for one review, owned: the item's taint, whether it was
/// pasted, pending, a fact, already confirmed, and the service's `pode_confirmar`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GateFacts {
    pub pending: bool,
    pub confirmed: bool,
    pub taint: Vec<String>,
    pub pasted: bool,
    pub is_fact: bool,
    /// The service's `pode_confirmar`.
    pub service_allows: bool,
}

impl GateFacts {
    /// The facts of a review as `review <id>` answers them: the item's ([`queue::item_gate`]) and, for a fact, the
    /// assertion's own taint, state and `pode_confirmar` too (either side saying no is a no).
    pub fn of(d: &ReviewDetail) -> GateFacts {
        let g = queue::item_gate(&d.item);
        let mut facts = GateFacts {
            pending: g.pending,
            confirmed: g.confirmed,
            taint: g.taint.to_vec(),
            pasted: g.pasted,
            is_fact: g.is_fact,
            service_allows: g.service_allows,
        };
        if let Some(a) = &d.fact {
            facts.confirmed |= a.status == explore::Status::Confirmed;
            facts.service_allows &= a.can_confirm;
            for t in &a.taint {
                if !facts.taint.contains(t) {
                    facts.taint.push(t.clone());
                }
            }
        }
        facts
    }

    fn gate(&self) -> Gate<'_> {
        Gate {
            pending: self.pending,
            confirmed: self.confirmed,
            taint: &self.taint,
            pasted: self.pasted,
            is_fact: self.is_fact,
            service_allows: self.service_allows,
        }
    }
}

/// The click on "Aprovar na memória" for `review`: asks the service for the item's facts now (`review <id>`, so
/// the check never rests on what a screen loaded earlier), then [`approve_as`] with this process's cgroup: reads
/// the token, sends it, wipes it. Returns the id of the assertion the service confirmed.
pub fn approve(sock: &Path, review: &str) -> Result<String, Refusal> {
    let cgroup = std::fs::read_to_string("/proc/self/cgroup").ok();
    if refused_by_cgroup(cgroup.as_deref()) {
        return Err(Refusal::AgentSlice);
    }
    let d = queue::review(sock, review).map_err(Refusal::Service)?;
    if d.item.id != review {
        return Err(Refusal::Service(ApiError::Broken(String::new())));
    }
    approve_as(sock, review, &GateFacts::of(&d), cgroup.as_deref())
}

/// [`approve`] with the item's facts and this process's cgroup text given (the tests play a window inside the
/// agents' slice, and items the rule refuses). Nothing is read before both checks pass: the window's cgroup, then
/// the rule of every screen on the item's facts. Only then is the token folder opened.
pub fn approve_as(
    sock: &Path,
    review: &str,
    facts: &GateFacts,
    cgroup: Option<&str>,
) -> Result<String, Refusal> {
    if refused_by_cgroup(cgroup) {
        return Err(Refusal::AgentSlice);
    }
    queue::approval(facts.gate()).map_err(Refusal::Gate)?;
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
pub(crate) mod witness {
    //! What the tests use to prove a key was never read nor sent: an inotify watch on the token folder, and a
    //! stand-in on the socket that writes down every request line before it answers (or passes the line on to a
    //! real service).

    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex};

    use rustix::fd::OwnedFd;
    use rustix::fs::inotify;

    /// Every open or read of a folder and of the files in it, from the moment it is made.
    pub struct Watch(OwnedFd);

    impl Watch {
        pub fn new(dir: &Path) -> Watch {
            let fd = inotify::init(inotify::CreateFlags::NONBLOCK | inotify::CreateFlags::CLOEXEC)
                .unwrap();
            inotify::add_watch(
                &fd,
                dir,
                inotify::WatchFlags::OPEN | inotify::WatchFlags::ACCESS,
            )
            .unwrap();
            Watch(fd)
        }

        /// Whether anything opened or read the folder or a file in it since the last look.
        pub fn touched(&self) -> bool {
            let mut buf = [0u8; 4096];
            let mut any = false;
            loop {
                match rustix::io::read(&self.0, &mut buf) {
                    Ok(n) if n > 0 => any = true,
                    Ok(_) => return any,
                    Err(e) if e == rustix::io::Errno::AGAIN => return any,
                    Err(e) => panic!("inotify: {e}"),
                }
            }
        }
    }

    /// The request lines a stand-in heard, in order.
    pub type Heard = Arc<Mutex<Vec<String>>>;

    /// A stand-in on `sock` that writes down each request line, then answers what `reply` makes of it.
    pub fn recorder(sock: &Path, reply: impl Fn(&str) -> String + Send + 'static) -> Heard {
        std::fs::create_dir_all(sock.parent().unwrap()).unwrap();
        let l = UnixListener::bind(sock).unwrap();
        let heard = Heard::default();
        let log = heard.clone();
        std::thread::spawn(move || {
            for s in l.incoming().flatten() {
                let mut line = String::new();
                if BufReader::new(&s).read_line(&mut line).is_err() {
                    continue;
                }
                log.lock().unwrap().push(line.clone());
                let mut answer = reply(&line);
                answer.push('\n');
                let _ = (&s).write_all(answer.as_bytes());
            }
        });
        heard
    }

    /// A `reply` that passes the line to the service on `real` and brings its answer back.
    pub fn forward(real: PathBuf) -> impl Fn(&str) -> String + Send + 'static {
        move |line| {
            let mut r = UnixStream::connect(&real).unwrap();
            r.write_all(line.as_bytes()).unwrap();
            let mut a = String::new();
            BufReader::new(&r).read_line(&mut a).unwrap();
            a.trim_end().to_owned()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PERSON: &str = "0::/user.slice/app.slice/x.scope\n";
    const KEY: &str = "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff";

    /// What the rule lets through: a pending fact the service allows.
    fn allowed() -> GateFacts {
        GateFacts {
            pending: true,
            is_fact: true,
            service_allows: true,
            ..GateFacts::default()
        }
    }

    /// `<runtime>/kalango/mind-confirm/rev-1.token` holding [`KEY`], private as the service leaves it. Returns the
    /// socket path under that runtime folder and the key file.
    fn planted(runtime: &Path) -> (PathBuf, PathBuf) {
        use std::os::unix::fs::PermissionsExt;
        let k = runtime.join("kalango");
        let dir = k.join("mind-confirm");
        std::fs::create_dir_all(&dir).unwrap();
        for d in [&k, &dir] {
            std::fs::set_permissions(d, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let key = dir.join("rev-1.token");
        std::fs::write(&key, KEY).unwrap();
        std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o600)).unwrap();
        (k.join("know.sock"), key)
    }

    /// The service's answer line to a confirmation.
    fn confirmed() -> String {
        serde_json::json!({"ok": true, "out": r#"{"id":"asr-1","confirmado":true}"#}).to_string()
    }

    #[test]
    fn a_window_among_the_agents_or_with_an_unreadable_cgroup_never_approves() {
        let agent = "0::/user.slice/user-1000.slice/user@1000.service/kalango.slice/kalango-agentes.slice/run-u7.scope\n";
        let person = "0::/user.slice/user-1000.slice/user@1000.service/app.slice/app-os.kalango.Mind.scope\n";
        assert!(refused_by_cgroup(Some(agent)));
        assert!(!refused_by_cgroup(Some(person)));
        assert!(refused_by_cgroup(None), "fails closed");
        // and the refusal comes before anything is read or sent: no socket, no token folder here
        let r = approve_as(
            Path::new("/nenhum/kalango/know.sock"),
            "rev-1",
            &allowed(),
            Some(agent),
        );
        assert_eq!(r, Err(Refusal::AgentSlice));
    }

    #[test]
    fn no_token_is_no_confirmation_and_the_screen_offers_a_new_key() {
        let d = tempfile::tempdir().unwrap();
        let sock = d.path().join("kalango").join("know.sock");
        assert_eq!(
            approve_as(&sock, "rev-1", &allowed(), Some(PERSON)),
            Err(Refusal::NoToken)
        );
        assert!(Refusal::NoToken.text().contains("new one"));
        assert_eq!(runtime_of(&sock).as_deref(), Some(d.path()));
    }

    #[test]
    fn the_rule_refuses_before_a_planted_key_is_read_or_sent() {
        let d = tempfile::tempdir().unwrap();
        let (sock, key) = planted(d.path());
        let heard = witness::recorder(&sock, |_| confirmed());
        let watch = witness::Watch::new(key.parent().unwrap());
        let refused = [
            GateFacts {
                taint: vec!["web".into()],
                ..allowed()
            },
            GateFacts {
                taint: vec!["paste".into()],
                pasted: true,
                ..allowed()
            },
            GateFacts {
                pasted: true,
                ..allowed()
            },
            GateFacts {
                service_allows: false,
                ..allowed()
            },
            GateFacts {
                pending: false,
                ..allowed()
            },
            GateFacts {
                is_fact: false,
                ..allowed()
            },
            GateFacts {
                confirmed: true,
                ..allowed()
            },
        ];
        for f in &refused {
            let why = queue::approval(f.gate()).expect_err("the rule says no");
            assert_eq!(
                approve_as(&sock, "rev-1", f, Some(PERSON)),
                Err(Refusal::Gate(why.clone())),
                "{f:?}"
            );
            assert_eq!(Refusal::Gate(why.clone()).text(), why);
        }
        assert!(
            !watch.touched(),
            "the key's folder was not even opened, the key not read"
        );
        assert!(
            heard.lock().unwrap().is_empty(),
            "nothing reached the socket"
        );
        assert_eq!(
            std::fs::read_to_string(&key).unwrap(),
            KEY,
            "the key is still there"
        );
        // the same setup does see a click the rule allows (so the checks above can fail): the key is read and sent
        let _ = watch.touched();
        assert_eq!(
            approve_as(&sock, "rev-1", &allowed(), Some(PERSON)),
            Ok("asr-1".to_owned())
        );
        assert!(watch.touched());
        let heard = heard.lock().unwrap();
        assert_eq!(heard.len(), 1);
        assert!(heard[0].contains("confirmar") && heard[0].contains(KEY));
    }

    #[test]
    fn the_click_asks_the_service_for_the_items_facts_and_a_pasted_item_never_reaches_its_key() {
        let d = tempfile::tempdir().unwrap();
        let (sock, key) = planted(d.path());
        // the service says the item is pasted outside content, though a key sits in the folder
        let heard = witness::recorder(&sock, |line| {
            if line.contains("confirmar") {
                return confirmed();
            }
            let item = serde_json::json!({"revisao": {
                "id": "rev-1", "tipo": "fato", "estado": "pendente", "referencia": "asr-1",
                "motivo": "colado", "criado_em": "", "tem_token": true, "taint": ["paste"],
                "pode_confirmar": false}});
            serde_json::json!({"ok": true, "out": item.to_string()}).to_string()
        });
        let watch = witness::Watch::new(key.parent().unwrap());
        assert!(
            matches!(approve(&sock, "rev-1"), Err(Refusal::Gate(why)) if why.contains("outside"))
        );
        assert!(!watch.touched(), "the key was not read");
        let heard = heard.lock().unwrap();
        assert_eq!(
            heard.len(),
            1,
            "only the question about the item: {heard:?}"
        );
        assert!(heard[0].contains("\"review\"") && !heard[0].contains("confirmar"));
        assert!(key.is_file());
    }

    #[test]
    fn the_facts_of_a_review_join_the_item_and_its_fact() {
        let item = queue::ReviewItem {
            id: "rev-1".into(),
            kind: "fato".into(),
            state: "pendente".into(),
            reason: "lembrar".into(),
            can_confirm: true,
            ..queue::ReviewItem::default()
        };
        let mut fact = explore::AssertionView::bare("asr-1", "x", explore::Status::Hypothesis, 0.5);
        fact.can_confirm = true;
        let d = ReviewDetail {
            item: item.clone(),
            detail: serde_json::Value::Null,
            fact: Some(fact.clone()),
        };
        assert_eq!(GateFacts::of(&d), allowed());
        assert_eq!(queue::approval(GateFacts::of(&d).gate()), Ok(()));
        // the fact's own taint counts even when the item lists none, and is not repeated
        let mut tainted = fact.clone();
        tainted.taint = vec!["web".into()];
        let mut d2 = d.clone();
        d2.item.taint = vec!["web".into()];
        d2.fact = Some(tainted.clone());
        assert_eq!(GateFacts::of(&d2).taint, ["web"]);
        d2.item.taint.clear();
        assert_eq!(GateFacts::of(&d2).taint, ["web"]);
        // a fact already confirmed, or one the service no longer allows
        let mut done = fact.clone();
        done.status = explore::Status::Confirmed;
        let f = GateFacts::of(&ReviewDetail {
            fact: Some(done),
            ..d.clone()
        });
        assert!(f.confirmed);
        let mut closed = fact;
        closed.can_confirm = false;
        let f = GateFacts::of(&ReviewDetail {
            fact: Some(closed),
            ..d.clone()
        });
        assert!(!f.service_allows);
        // a pasted item, decided, or of another kind
        let f = GateFacts::of(&ReviewDetail {
            item: queue::ReviewItem {
                reason: "colado".into(),
                state: "decidido".into(),
                kind: "cofre".into(),
                ..item
            },
            fact: None,
            ..d
        });
        assert!(f.pasted && !f.pending && !f.is_fact);
    }

    #[test]
    fn the_request_line_carries_the_token_only_as_a_socket_argument_and_is_wiped() {
        let line = Line {
            args: ["--json", "confirmar", "--token", "abc", "--", "rev-1"],
        };
        // built as `send` builds it: in a buffer that never grows
        let mut b = Vec::with_capacity(LINE_CAPACITY);
        serde_json::to_writer(&mut b, &line).unwrap();
        b.push(b'\n');
        // the service parses it as its own request
        let req: know_daemon::Request = serde_json::from_slice(&b).unwrap();
        assert_eq!(
            req.args,
            ["--json", "confirmar", "--token", "abc", "--", "rev-1"]
        );
        let (at, len, capacity) = (b.as_ptr(), b.len(), b.capacity());
        assert_eq!(capacity, LINE_CAPACITY);
        wipe(&mut b);
        // every byte that held the line is 0, in the same allocation: no copy of the token was made or left
        assert!(b.iter().all(|&x| x == 0), "{b:?}");
        assert_eq!((b.as_ptr(), b.len(), b.capacity()), (at, len, capacity));
    }
}
