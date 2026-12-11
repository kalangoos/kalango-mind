//! Who is on the other end of the socket (docs/PLANO.md §5.2): `SO_PEERCRED` gives uid and pid; the pid's cgroup
//! says whether it runs inside the agents' slice. The uid check follows Kalango Train's daemon (`train-ingest`
//! `peer.rs`: exact match with our uid); the cgroup check is the Mind's addition.
//!
//! Limit: the pid is read at connection time; a process that connects and then exits could have its pid reused
//! before `/proc/<pid>/cgroup` is read. The window is microseconds and the uid check does not depend on it.

use std::os::unix::net::UnixStream;

/// The slice where kalangod runs agents, their tools and connectors.
pub const AGENTS_SLICE: &str = "kalango-agentes.slice";

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum PeerError {
    #[error("refused: another user (uid {0})")]
    OtherUser(u32),
    #[error("refused: the caller runs inside {0} (agents reach knowledge only through kalangod's tools)")]
    AgentSlice(String),
    #[error("refused: the caller's credentials could not be read")]
    Unknown,
}

/// The slice whose members are refused. The trust boundary is fixed: an environment variable the caller controls
/// never picks it. Only a build with the `test-hooks` feature (tests; never the released binaries) honours
/// `KALANGO_KNOWD_AGENT_SLICE`, and only that build reads it at all (`tests/trust_boundary.rs` keeps it so).
pub fn agents_slice() -> String {
    slice_for(test_slice_override(), cfg!(feature = "test-hooks"))
}

/// Test builds: the tests play an agent by naming their own cgroup leaf as the agents' slice.
#[cfg(feature = "test-hooks")]
fn test_slice_override() -> Option<String> {
    std::env::var("KALANGO_KNOWD_AGENT_SLICE").ok()
}

/// Released binaries: the environment is not read.
#[cfg(not(feature = "test-hooks"))]
fn test_slice_override() -> Option<String> {
    None
}

/// [`agents_slice`] with its inputs explicit (so the production rule is testable inside a test build).
pub fn slice_for(override_value: Option<String>, test_hooks: bool) -> String {
    match override_value {
        Some(v) if test_hooks && !v.is_empty() => v,
        _ => AGENTS_SLICE.into(),
    }
}

/// Whether a `/proc/<pid>/cgroup` text places the process inside `slice` (any path component).
pub fn in_slice(cgroup: &str, slice: &str) -> bool {
    cgroup
        .lines()
        .filter_map(|l| l.splitn(3, ':').nth(2))
        .any(|path| path.split('/').any(|c| c == slice))
}

/// kalangod's unit: what connects from it (its helper runs as the person, inside this cgroup) is the broker of the
/// agents' requests, and every such request must name its agent ([`broker_request_allowed`]).
pub const BROKER_UNIT: &str = "kalangod.service";

/// kalangod's unit as this build sees it: always [`BROKER_UNIT`], except in a `test-hooks` build, where a test may
/// name its own cgroup leaf (`KALANGO_KNOWD_BROKER_UNIT`) to play kalangod. Fixed like the agents' slice.
pub fn broker_unit() -> String {
    match test_broker_override() {
        Some(v) if cfg!(feature = "test-hooks") && !v.is_empty() => v,
        _ => BROKER_UNIT.into(),
    }
}

/// Test builds: a test plays kalangod by naming its own cgroup leaf as kalangod's unit.
#[cfg(feature = "test-hooks")]
fn test_broker_override() -> Option<String> {
    std::env::var("KALANGO_KNOWD_BROKER_UNIT").ok()
}

/// Released binaries: the environment is not read.
#[cfg(not(feature = "test-hooks"))]
fn test_broker_override() -> Option<String> {
    None
}

/// Who connected, as [`check`] read it once: its pid, and whether it runs inside kalangod's unit (the same read
/// of its cgroup that cleared it of the agents' slice: no second read that could fail open).
#[derive(Debug, PartialEq, Eq)]
pub struct Peer {
    pub pid: u32,
    pub from_broker: bool,
}

/// Defense in depth: a request from kalangod with no agent named would run as the person (a tool of kalangod that
/// forgot the field). Refused: kalangod speaks to the Mind only for agents.
pub fn broker_request_allowed(from_broker: bool, agent: Option<&str>) -> bool {
    !from_broker || agent.is_some()
}

/// Checks the peer of `s`: same uid, not in `agent_slice`; refused when its cgroup cannot be read.
pub fn check(s: &UnixStream, agent_slice: &str) -> Result<Peer, PeerError> {
    let cred = rustix::net::sockopt::socket_peercred(s).map_err(|_| PeerError::Unknown)?;
    let uid = cred.uid.as_raw();
    if uid != rustix::process::getuid().as_raw() {
        return Err(PeerError::OtherUser(uid));
    }
    let pid = cred.pid.as_raw_nonzero().get();
    let cg =
        std::fs::read_to_string(format!("/proc/{pid}/cgroup")).map_err(|_| PeerError::Unknown)?;
    if in_slice(&cg, agent_slice) {
        return Err(PeerError::AgentSlice(agent_slice.to_owned()));
    }
    Ok(Peer {
        pid: pid as u32,
        from_broker: in_slice(&cg, &broker_unit()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_environment_cannot_pick_the_trust_boundary_in_production() {
        // production (no test-hooks): whatever the variable says, the real slice
        for v in [
            None,
            Some("outro.slice".to_owned()),
            Some(String::new()),
            Some("app.slice".into()),
        ] {
            assert_eq!(slice_for(v, false), AGENTS_SLICE);
        }
        // only a test build honours it
        assert_eq!(slice_for(Some("x.scope".into()), true), "x.scope");
        assert_eq!(slice_for(None, true), AGENTS_SLICE);
    }

    #[test]
    fn what_comes_from_kalangod_names_its_agent() {
        let kalangod = "0::/system.slice/kalangod.service\n";
        let shell =
            "0::/user.slice/user-1000.slice/user@1000.service/app.slice/kalango-shell.service\n";
        assert!(in_slice(kalangod, BROKER_UNIT) && !in_slice(shell, BROKER_UNIT));
        assert!(!broker_request_allowed(true, None));
        assert!(broker_request_allowed(true, Some("a1")));
        assert!(broker_request_allowed(false, None));
        // this test's own connection is not kalangod's
        let (a, _b) = UnixStream::pair().unwrap();
        assert!(!check(&a, AGENTS_SLICE).unwrap().from_broker);
    }

    #[test]
    fn slices() {
        let agent = "0::/user.slice/user-1000.slice/user@1000.service/kalango-agentes.slice/agente-a1.scope\n";
        assert!(in_slice(agent, AGENTS_SLICE));
        let shell =
            "0::/user.slice/user-1000.slice/user@1000.service/app.slice/kalango-shell.service\n";
        assert!(!in_slice(shell, AGENTS_SLICE));
        // a name that only contains the slice name is not inside it
        assert!(!in_slice(
            "0::/user.slice/x-kalango-agentes.slice.bak/y\n",
            AGENTS_SLICE
        ));
        // cgroup v1 style lines
        assert!(in_slice(
            "12:pids:/kalango-agentes.slice/a\n1:name=systemd:/x\n",
            AGENTS_SLICE
        ));
    }

    #[test]
    fn socketpair_is_our_uid_and_our_cgroup() {
        let (a, _b) = UnixStream::pair().unwrap();
        assert_eq!(check(&a, AGENTS_SLICE).unwrap().pid, std::process::id());
        // our own cgroup as the "agents" slice: refused
        let cg = std::fs::read_to_string("/proc/self/cgroup").unwrap();
        let last = cg
            .lines()
            .last()
            .unwrap()
            .rsplit('/')
            .next()
            .unwrap()
            .to_owned();
        if !last.is_empty() {
            assert_eq!(check(&a, &last), Err(PeerError::AgentSlice(last.clone())));
        }
    }
}
