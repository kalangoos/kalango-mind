//! The app's arguments, and a second call while the window is open (docs/TELAS.md §5.4): the app is unique, and the
//! second process only hands its command line to the first, which moves its window to the section it asks for.

use crate::{parse_call, ui::Section, Call};

fn args(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| (*s).to_owned()).collect()
}

#[test]
fn a_call_opens_a_section_a_fact_and_a_search() {
    assert_eq!(
        parse_call(&args(&["--section", "review"])),
        Ok(Call::Open {
            section: Some(Section::Review),
            fact: None,
            search: None
        })
    );
    assert_eq!(
        parse_call(&args(&[
            "--section",
            "why",
            "--fact",
            "asr-1",
            "--search",
            "Farol"
        ])),
        Ok(Call::Open {
            section: Some(Section::Why),
            fact: Some("asr-1".into()),
            search: Some("Farol".into())
        })
    );
    assert_eq!(
        parse_call(&[]),
        Ok(Call::Open {
            section: None,
            fact: None,
            search: None
        })
    );
    assert_eq!(parse_call(&args(&["-h"])), Ok(Call::Help));
    assert_eq!(
        parse_call(&args(&[
            "--comparar",
            "c.png",
            "o.png",
            "m.png",
            "1,2,3,4",
            "x"
        ])),
        Ok(Call::Compare(
            "c.png".into(),
            "o.png".into(),
            "m.png".into(),
            vec![(1, 2, 3, 4)]
        ))
    );
    for bad in [
        &["--section"][..],
        &["--section", "nada"],
        &["--fact", ""],
        &["--search", "  "],
        &["--outra"],
    ] {
        assert!(parse_call(&args(bad)).is_err(), "{bad:?}");
    }
}

/// A second `kalango-mind-app --section review` while the window is open on the Explorer: it exits at once, and the
/// open window moves to the review queue (it used to only come forward, since the second call's arguments never
/// reached it). Needs a virtual display and the test build, like the display tests:
/// `cargo build -p know-app --features test-hooks && KALANGO_MIND_DISPLAY=:98 cargo test -p know-app -- --ignored
/// a_second_call`. The two calls meet on a private session bus of the test's own (`dbus-daemon`).
#[test]
#[ignore = "needs a virtual display and the app built: see the note"]
fn a_second_call_moves_the_open_window_to_its_section() {
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    let display =
        std::env::var("KALANGO_MIND_DISPLAY").expect("KALANGO_MIND_DISPLAY: a virtual X display");
    assert!(
        !matches!(display.as_str(), ":0" | ":0.0" | ""),
        "never the person's display"
    );
    let app = crate::service_tests::built(
        "kalango-mind-app",
        "know-app",
        "cargo build -p know-app --features test-hooks",
    );
    let w = crate::service_tests::World::new();
    let home = w.data.parent().unwrap().join("h");
    std::fs::create_dir_all(&home).unwrap();
    let mut bus = Command::new("dbus-daemon")
        .args(["--session", "--nofork", "--print-address=1"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("dbus-daemon");
    let mut address = String::new();
    BufReader::new(bus.stdout.take().unwrap())
        .read_line(&mut address)
        .unwrap();
    let address = address.trim().to_owned();
    let call = |a: &[&str]| {
        let mut c = Command::new(&app);
        c.args(a)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", &home)
            .env("XDG_RUNTIME_DIR", &w.run)
            .env("XDG_DATA_HOME", &w.data)
            .env("XDG_CONFIG_HOME", home.join("config"))
            .env("XDG_CACHE_HOME", home.join("cache"))
            .env("DISPLAY", &display)
            .env("GDK_BACKEND", "x11")
            .env("GSETTINGS_BACKEND", "memory")
            .env("GTK_A11Y", "none")
            .env("NO_AT_BRIDGE", "1")
            .env("DBUS_SESSION_BUS_ADDRESS", &address)
            .env("KALANGO_MIND_KNOWD", "/nonexistent/kalango-knowd")
            .stdout(Stdio::null());
        c
    };
    let log = home.join("primeira.log");
    let mut first = call(&["--section", "explorer"])
        .stderr(std::fs::File::create(&log).unwrap())
        .spawn()
        .unwrap();
    let said = |what: &str| {
        std::fs::read_to_string(&log)
            .unwrap_or_default()
            .contains(what)
    };
    let wait = |what: &str| {
        let t = Instant::now();
        while !said(what) && t.elapsed() < Duration::from_secs(90) {
            std::thread::sleep(Duration::from_millis(100));
        }
        said(what)
    };
    let opened = wait("página explorer");
    let second = call(&["--section", "review"])
        .stderr(Stdio::null())
        .status();
    let moved = wait("página review");
    let still = first.try_wait().unwrap().is_none();
    let _ = first.kill();
    let _ = first.wait();
    let _ = bus.kill();
    let _ = bus.wait();
    let text = std::fs::read_to_string(&log).unwrap_or_default();
    assert!(opened, "the first call did not open the Explorer:\n{text}");
    assert!(
        second.as_ref().is_ok_and(|s| s.success()),
        "the second call: {second:?}"
    );
    assert!(still, "the first window closed:\n{text}");
    assert!(
        moved,
        "the open window did not move to the review queue:\n{text}"
    );
}
