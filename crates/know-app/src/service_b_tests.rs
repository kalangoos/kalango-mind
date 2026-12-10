//! The calls of the vault, settings and shell screens against the real `kalango-knowd` (a private subprocess and
//! temporary folders; the vault is the invented corpus of `testes/corpus-cofre`). Same setup as `service_tests.rs`;
//! build the binaries first: `scripts/cargo-limitado.sh build -p know-daemon -p know-cli`.

use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use crate::api::ApiError;
use crate::daemon;
use crate::service;

fn bin(name: &str) -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    let p = exe.parent().unwrap().parent().unwrap().join(name);
    assert!(p.is_file(), "{} not built", p.display());
    p
}

struct World {
    _dir: tempfile::TempDir,
    run: PathBuf,
    data: PathBuf,
    sock: PathBuf,
    knowd: Option<Child>,
}

impl World {
    fn new() -> World {
        let dir = tempfile::Builder::new()
            .prefix("mb")
            .tempdir_in("/tmp")
            .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let (run, data) = (dir.path().join("r"), dir.path().join("d"));
        for d in [&run, &data] {
            std::fs::create_dir_all(d).unwrap();
            std::fs::set_permissions(d, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let sock = run.join("kalango").join("know.sock");
        World {
            _dir: dir,
            run,
            data,
            sock,
            knowd: None,
        }
    }

    fn cli(&self, args: &[&str]) {
        let out = Command::new(bin("kalango-mind"))
            .args(args)
            .env("XDG_RUNTIME_DIR", &self.run)
            .env("XDG_DATA_HOME", &self.data)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn start(&mut self) {
        self.knowd = Some(
            Command::new(bin("kalango-knowd"))
                .env("XDG_RUNTIME_DIR", &self.run)
                .env("XDG_DATA_HOME", &self.data)
                .env("KALANGO_KNOWD_WATCH", "0")
                .env("KALANGO_KNOWD_IDLE_SECS", "3600")
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap(),
        );
        for _ in 0..100 {
            if daemon::request(
                &self.sock,
                &daemon::json_args(&["status"]),
                Duration::from_secs(2),
            )
            .is_ok()
            {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("the service did not answer");
    }
}

impl Drop for World {
    fn drop(&mut self) {
        if let Some(mut c) = self.knowd.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

fn corpus() -> String {
    format!("{}/../../testes/corpus-cofre", env!("CARGO_MANIFEST_DIR"))
}

#[test]
fn the_vault_sync_report_and_the_full_counts_come_from_the_real_service() {
    let mut w = World::new();
    w.cli(&["init", "--vault", w.data.join("cofre").to_str().unwrap()]);
    w.cli(&["vault", "import", &corpus()]);
    w.start();
    let stats = service::stats(&w.sock).unwrap();
    assert_eq!(stats.vaults, 1);
    assert!(
        stats.documents > 40 && stats.units > 0 && stats.tags > 0,
        "{stats:?}"
    );
    assert!(stats.db_bytes > 0);
    // a second read of an unchanged vault changes nothing: everything is "unchanged"
    let r = service::vault_sync(&w.sock).unwrap();
    assert_eq!(
        r.import.added + r.import.changed + r.import.removed,
        0,
        "{r:?}"
    );
    assert_eq!(r.import.unchanged, stats.documents);
    assert!(r.import.errors.is_empty());
}

#[test]
fn the_service_lists_the_vaults_and_the_screen_reads_them() {
    let mut w = World::new();
    w.cli(&["init", "--vault", w.data.join("cofre").to_str().unwrap()]);
    w.cli(&["vault", "import", &corpus()]);
    w.start();
    let v = service::vaults(&w.sock).unwrap();
    assert!(!v.is_empty(), "{v:?}");
    let corpus_vault = v
        .iter()
        .find(|x| x.counts.notes > 40)
        .expect("the imported corpus is listed");
    assert!(
        corpus_vault.present && corpus_vault.last_scan.is_some(),
        "{corpus_vault:?}"
    );
    // the invented corpus holds a hidden order and links that wait: the vault asks for attention
    assert_eq!(corpus_vault.state, "atencao");
    let m = crate::vault_view::Model {
        stats: Some(service::stats(&w.sock).unwrap()),
        vaults: Some(v),
        ..Default::default()
    };
    assert!(crate::vault_view::status_chip(&m)
        .unwrap()
        .text
        .contains("waiting for you"));
}

#[test]
fn nobody_listening_is_off() {
    let w = World::new();
    assert_eq!(service::stats(&w.sock), Err(ApiError::Off));
}

#[test]
fn the_shells_left_are_requests_the_service_does_not_answer_yet() {
    let mut w = World::new();
    w.cli(&["init"]);
    w.start();
    // grants and the context log are requests (G, X): the day one of these answers, its shell must light up
    for cmd in [["grants"], ["context"], ["timeline"], ["why"]] {
        let a = daemon::request(&w.sock, &daemon::json_args(&cmd), Duration::from_secs(5)).unwrap();
        assert!(!a.ok, "{cmd:?} exists now: the shell must light up");
    }
}
