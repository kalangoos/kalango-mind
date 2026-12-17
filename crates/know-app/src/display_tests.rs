//! The app on a display (docs/TELAS.md §8.3), against a private service with the invented corpus: every screen at
//! every width from 480 to 1640, and the frame of every screen against its golden from the FigCraft file.
//!
//! It needs a virtual X display (a Xvfb, never the person's `:0`) and the app built from this tree, so it is
//! `#[ignore]` and runs on purpose:
//! `cargo build -p know-app --features test-hooks -p know-daemon -p know-cli && \
//! FONTCONFIG_FILE=~/.cache/mind-app/fontes/fonts.conf KALANGO_MIND_DISPLAY=:98 cargo test -p know-app -- --ignored display_`
//! (the fontconfig must find Inter; the log and export screens click and act through hooks only a test build has).
//! The captures, their geometry and each screen's pixel numbers and difference map go to `target/<profile>/mind-capturas/`
//! (never the repository; `KALANGO_MIND_CAPTURAS` moves them). `KALANGO_MIND_TELAS=review,first-use` runs only those.
//!
//! Two checks:
//! - **auto-adjust**: at every width the window keeps the size it was given (no content forces it wider or taller)
//!   and no named widget sticks out of it sideways; the graph (the Explorer's, focused on "Farol", and the "Why"
//!   page's) is on screen with its nodes apart from each other and from the controls over it;
//! - **geometry, ±1 px**: the named widgets that stand for nodes of the design's frame ([`WIDE_ANCHORS`],
//!   [`NARROW_ANCHORS`], [`COLUMNS`]) sit where the golden's node sits. The design draws a 1 px window border the
//!   app leaves to the compositor, so a node held to the left or top edge is 1 px further in on the golden, and one
//!   held to the right or bottom edge 1 px further out.
//!
//! The pixel difference against the golden is written down with its map for the eye, and judged only as a regression
//! guard: the screens show the corpus's data, not the design's, so `tests/pixel.toml` freezes each golden's measured
//! numbers plus a small margin. What says "as the design" is the frame above (TELAS §11).

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::pixel::{self, Image};
use crate::service_tests::{bin, built, imported_world, target_dir, World};

const BUILD_APP: &str = "build the app from this tree first: \
    `cargo build -p know-app --features test-hooks -p know-daemon -p know-cli`";

/// The app at its path is a test build (`--features test-hooks`): the screens that click a button or run an action
/// through a variable need one, and the released binary never has those hooks.
fn test_build_app() {
    let p = built("kalango-mind-app", "know-app", BUILD_APP);
    let bytes = std::fs::read(&p).unwrap();
    let mark = crate::TEST_BUILD_MARK.as_bytes();
    assert!(
        bytes.windows(mark.len()).any(|w| w == mark),
        "{} has no test hooks: {BUILD_APP}",
        p.display()
    );
}

/// How long one capture may take: the app quits by itself once it has drawn.
const CAPTURE_LIMIT: Duration = Duration::from_secs(20);

/// Widths that cross every break of the screens: the narrow layout (< 700), the wide one's tightest point, and up to
/// the design's 1640.
const WIDTHS: [u32; 8] = [480, 600, 699, 700, 860, 1024, 1280, 1640];

/// Which edge of the window a node is held to.
#[derive(Clone, Copy)]
enum Edge {
    Start,
    End,
}

/// `(widget name, golden node name, horizontal edge, vertical edge)` of the wide frame: the rail and the toolbar.
const WIDE_ANCHORS: [(&str, &str, Edge, Edge); 14] = [
    ("nav-explorer", "Explorador", Edge::Start, Edge::Start),
    ("nav-review", "Revisão", Edge::Start, Edge::Start),
    ("nav-timeline", "Linha do tempo", Edge::Start, Edge::Start),
    ("nav-vault", "Cofre", Edge::Start, Edge::Start),
    ("nav-context", "Contexto", Edge::Start, Edge::Start),
    ("nav-permissions", "Permissões", Edge::Start, Edge::Start),
    ("nav-quarantine", "Quarentena", Edge::Start, Edge::Start),
    (
        "nav-forget",
        "Esquecer e exportar",
        Edge::Start,
        Edge::Start,
    ),
    ("nav-settings", "Ajustes", Edge::Start, Edge::End),
    ("search", "Buscar ou pedir", Edge::End, Edge::Start),
    ("menu", "menu", Edge::End, Edge::Start),
    ("controls", "Controles da janela", Edge::End, Edge::Start),
    ("winctl-max", "max", Edge::End, Edge::Start),
    ("winctl-close", "close", Edge::End, Edge::Start),
];

/// The same for the narrow frame (480 px): the window's controls.
const NARROW_ANCHORS: [(&str, &str, Edge, Edge); 3] = [
    ("controls", "Controles da janela", Edge::End, Edge::Start),
    ("winctl-max", "max", Edge::End, Edge::Start),
    ("winctl-close", "close", Edge::End, Edge::Start),
];

/// Columns whose width the design fixes, per wide golden: `(golden, widget name, golden node name)`. Only the width
/// is held (the column's place follows the rail and the page's margins, already held above).
const COLUMNS: [(&str, &str, &str); 7] = [
    ("fila-de-revisao-largo", "review-list", "Fila"),
    ("quarentena-largo", "quarantine-list", "Quarentena"),
    ("explorador-largo", "results-panel", "Resultados"),
    ("explorador-largo", "inspector-panel", "Inspetor do nó"),
    ("permissoes-por-agente-largo", "agents-list", "Agentes"),
    ("inspetor-de-contexto-largo", "tasks-list", "Tarefas"),
    ("esquecer-e-exportar-largo", "export-panel", "direita"),
];

/// One screen: its name in the files, the app's arguments, and its goldens (wide, narrow).
struct Screen {
    name: &'static str,
    args: Vec<String>,
    wide: &'static str,
    narrow: &'static str,
}

fn screens(fact: &str) -> Vec<Screen> {
    let section = |s: &str| vec!["--section".to_owned(), s.to_owned()];
    let with_fact = |s: &str| {
        let mut a = section(s);
        a.extend(["--fact".to_owned(), fact.to_owned()]);
        a
    };
    vec![
        Screen {
            name: "review",
            args: section("review"),
            wide: "fila-de-revisao-largo",
            narrow: "fila-de-revisao-estreito-480",
        },
        Screen {
            name: "explorer",
            // focused on a node, as the design draws it: the graph of "Farol" beside the results
            args: vec![
                "--section".to_owned(),
                "explorer".to_owned(),
                "--search".to_owned(),
                "Farol".to_owned(),
            ],
            wide: "explorador-largo",
            narrow: "explorador-estreito-480",
        },
        Screen {
            name: "fact",
            args: vec!["--fact".to_owned(), fact.to_owned()],
            wide: "detalhe-do-fato-largo",
            narrow: "detalhe-do-fato-estreito-480",
        },
        Screen {
            name: "timeline",
            args: with_fact("timeline"),
            wide: "linha-do-tempo-de-um-fato-largo",
            narrow: "linha-do-tempo-de-um-fato-estreito-480",
        },
        Screen {
            name: "why",
            args: with_fact("why"),
            wide: "por-que-voce-acredita-nisso-largo",
            narrow: "por-que-passo-2-de-3-estreito-480",
        },
        Screen {
            name: "vault",
            args: section("vault"),
            wide: "sincronizacao-do-cofre-largo",
            narrow: "sincronizacao-do-cofre-estreito-480",
        },
        Screen {
            name: "context",
            args: section("context"),
            wide: "inspetor-de-contexto-largo",
            narrow: "inspetor-de-contexto-estreito-480",
        },
        Screen {
            name: "permissions",
            args: section("permissions"),
            wide: "permissoes-por-agente-largo",
            narrow: "permissoes-por-agente-estreito-480",
        },
        Screen {
            name: "quarantine",
            args: section("quarantine"),
            wide: "quarentena-largo",
            narrow: "quarentena-estreito-480",
        },
        Screen {
            name: "forget",
            args: section("forget"),
            wide: "esquecer-e-exportar-largo",
            narrow: "esquecer-estreito-480",
        },
        Screen {
            name: "settings",
            args: section("settings"),
            wide: "ajustes-largo",
            narrow: "ajustes-estreito-480",
        },
    ]
}

/// The display the test draws on: a virtual one given on purpose, never the person's.
fn display() -> String {
    let d = std::env::var("KALANGO_MIND_DISPLAY").unwrap_or_else(|_| {
        panic!("set KALANGO_MIND_DISPLAY to a virtual X display (a Xvfb, e.g. :98); never the person's :0")
    });
    assert!(
        !matches!(d.as_str(), ":0" | ":0.0" | "") && !d.starts_with("wayland"),
        "never the person's display ({d})"
    );
    d
}

/// Where the captures go: `target/<profile>/mind-capturas/`, or `$KALANGO_MIND_CAPTURAS` (one folder per work tree
/// when several share a target folder).
fn out_dir() -> PathBuf {
    let d = std::env::var_os("KALANGO_MIND_CAPTURAS")
        .map(PathBuf::from)
        .unwrap_or_else(|| target_dir().join("mind-capturas"));
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// The screens to run: all, or only those named in `$KALANGO_MIND_TELAS` (`review,quarantine`; `first-use` for the
/// first use), to look at a few while working on them.
fn wanted(name: &str) -> bool {
    std::env::var("KALANGO_MIND_TELAS").map_or(true, |v| v.split(',').any(|n| n.trim() == name))
}

fn golden_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testes/design")
}

type Geometry = serde_json::Map<String, serde_json::Value>;

struct Shot {
    image: Image,
    geometry: Geometry,
}

/// A rectangle of the geometry dump or of a golden node.
#[derive(Clone, Copy, Debug)]
struct Rect {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

impl Rect {
    fn of(v: &serde_json::Value) -> Option<Rect> {
        Some(Rect {
            x: v.get("x")?.as_f64()?,
            y: v.get("y")?.as_f64()?,
            w: v.get("w")?.as_f64()?,
            h: v.get("h")?.as_f64()?,
        })
    }
}

/// Runs the app once at `width` × `height` on the private service and reads back its capture and geometry.
fn shoot(w: &World, name: &str, width: u32, height: u32, args: &[String]) -> Shot {
    shoot_with(w, name, width, height, args, &[])
}

/// [`shoot`], with more variables for the app (`env`, set after the others: a `PATH` there replaces the test's).
fn shoot_with(
    w: &World,
    name: &str,
    width: u32,
    height: u32,
    args: &[String],
    env: &[(&str, std::ffi::OsString)],
) -> Shot {
    let out = out_dir();
    let png = out.join(format!("{name}.png"));
    let json = out.join(format!("{name}.json"));
    let log = out.join(format!("{name}.log"));
    let _ = std::fs::remove_file(&png);
    let _ = std::fs::remove_file(&json);
    let home = w.data.parent().unwrap().join("h");
    std::fs::create_dir_all(&home).unwrap();
    let mut command = Command::new(built("kalango-mind-app", "know-app", BUILD_APP));
    command
        .args(args)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", &home)
        .env("XDG_RUNTIME_DIR", &w.run)
        .env("XDG_DATA_HOME", &w.data)
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("XDG_CACHE_HOME", home.join("cache"))
        .env("XDG_STATE_HOME", home.join("state"))
        .env("LANG", "pt_BR.UTF-8")
        .env("LC_ALL", "pt_BR.UTF-8")
        .env("DISPLAY", display())
        .env("GDK_BACKEND", "x11")
        .env("GSETTINGS_BACKEND", "memory")
        .env("NO_AT_BRIDGE", "1")
        .env("DBUS_SESSION_BUS_ADDRESS", "disabled:")
        .env("GTK_A11Y", "none")
        .env("FONTCONFIG_FILE", fonts())
        .env("KALANGO_MIND_NON_UNIQUE", "1")
        .env("KALANGO_MIND_TAMANHO", format!("{width}x{height}"))
        .env("KALANGO_MIND_TEMA", "escuro")
        .env("KALANGO_MIND_KNOWD", bin("kalango-knowd"))
        .env("KALANGO_MIND_CAPTURA", &png)
        .env("KALANGO_MIND_CAPTURA_MS", "1500")
        .env("KALANGO_MIND_GEOMETRIA", &json)
        .stdout(Stdio::null())
        .stderr(std::fs::File::create(&log).unwrap());
    // the first use opens only when asked (the Explorer offers it on an empty service): its captures ask for it
    if name.starts_with("first-use") {
        command.env("KALANGO_MIND_PRIMEIRO_USO", "1");
    }
    for (k, v) in env {
        command.env(k, v);
    }
    let mut child = command.spawn().unwrap();
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if started.elapsed() > CAPTURE_LIMIT {
            let _ = child.kill();
            let _ = child.wait();
            panic!("{name}: the app did not finish its capture in {CAPTURE_LIMIT:?}");
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    let image = Image::load(&png).unwrap_or_else(|e| {
        // the app's own words say why: a crash, a refused service, a display error
        let said = std::fs::read_to_string(&log).unwrap_or_default();
        let tail: Vec<&str> = said.lines().rev().take(12).collect();
        let tail: Vec<&str> = tail.into_iter().rev().collect();
        panic!(
            "{name}: no capture ({e}); the app ended with {status}:\n{}",
            tail.join("\n")
        )
    });
    let text =
        std::fs::read_to_string(&json).unwrap_or_else(|e| panic!("{name}: no geometry ({e})"));
    let geometry = serde_json::from_str::<serde_json::Value>(&text)
        .ok()
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_else(|| panic!("{name}: the geometry is not a JSON object"));
    Shot { image, geometry }
}

/// The id of a fact of the corpus (the first assertion of the entity "Farol").
fn a_fact(w: &World) -> String {
    let answer = crate::api::search(&w.sock, "Farol", crate::explore::SEARCH_LIMIT).unwrap();
    let rows = crate::explore::rows(&answer);
    let target = rows
        .iter()
        .find(|r| r.kind == crate::explore::RowKind::Entity && r.title == "Farol")
        .and_then(|r| r.target.clone())
        .expect("the corpus has the entity Farol");
    let node = crate::api::show(&w.sock, &target).unwrap();
    node.assertions
        .first()
        .map(|a| a.id.clone())
        .expect("Farol has an assertion")
}

/// What is wrong with a capture asked at `width` × `height`: a window grown past its size, or a named widget
/// outside it sideways (1 px of slack for rounding).
fn fit_problems(shot: &Shot, width: u32, height: u32) -> Vec<String> {
    let mut out = Vec::new();
    if shot.image.width != width as usize || shot.image.height != height as usize {
        out.push(format!(
            "the window is {}×{}, not the {width}×{height} it was given (some content does not shrink)",
            shot.image.width, shot.image.height
        ));
    }
    let right = f64::from(width) + 1.0;
    for (name, v) in &shot.geometry {
        // the graph's nodes are drawn inside its canvas, clipped by it: the context may run past its edges
        if name.starts_with("nó") || name == "minimapa" {
            continue;
        }
        let Some(r) = Rect::of(v) else { continue };
        if r.w > 0.0 && (r.x < -1.0 || r.x + r.w > right) {
            out.push(format!(
                "{name} goes from x={} to x={} (the window is {width} px wide)",
                r.x,
                r.x + r.w
            ));
        }
    }
    out
}

fn golden_nodes(golden: &str) -> (Rect, Vec<(String, Rect)>) {
    let path = golden_dir().join(format!("{golden}.json"));
    let v: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display())),
    )
    .unwrap();
    let frame = Rect {
        x: 0.0,
        y: 0.0,
        w: v["w"].as_f64().unwrap(),
        h: v["h"].as_f64().unwrap(),
    };
    let nodes = v["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|n| Some((n.get("name")?.as_str()?.to_owned(), Rect::of(n)?)))
        .collect();
    (frame, nodes)
}

/// Where a golden node is expected in the app's coordinates (see the module's note on the 1 px border).
fn expected(node: Rect, h: Edge, v: Edge) -> Rect {
    let shift = |e: Edge| match e {
        Edge::Start => -1.0,
        Edge::End => 1.0,
    };
    Rect {
        x: node.x + shift(h),
        y: node.y + shift(v),
        ..node
    }
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1.0
}

/// The anchors of one capture against its golden, as a list of misses.
fn geometry_problems(
    shot: &Shot,
    golden: &str,
    anchors: &[(&str, &str, Edge, Edge)],
) -> Vec<String> {
    let (_, nodes) = golden_nodes(golden);
    let node = |n: &str| nodes.iter().find(|(name, _)| name == n).map(|(_, r)| *r);
    let mut out = Vec::new();
    for (widget, design, h, v) in anchors {
        let Some(g) = node(design) else {
            out.push(format!("{golden} has no node “{design}”"));
            continue;
        };
        let Some(a) = shot.geometry.get(*widget).and_then(Rect::of) else {
            out.push(format!("{widget} is not on screen"));
            continue;
        };
        let e = expected(g, *h, *v);
        if !(close(a.x, e.x) && close(a.y, e.y) && close(a.w, e.w) && close(a.h, e.h)) {
            out.push(format!(
                "{widget} is {a:?}, the design's “{design}” is {e:?}"
            ));
        }
    }
    for (g, widget, design) in COLUMNS.iter().filter(|(g, _, _)| *g == golden) {
        // the column is the widest node of its name (the rail's item of the same name is 44 px)
        let column = nodes
            .iter()
            .filter(|(name, _)| name == design)
            .map(|(_, r)| *r)
            .max_by(|a, b| a.w.total_cmp(&b.w));
        let (Some(n), Some(a)) = (column, shot.geometry.get(*widget).and_then(Rect::of)) else {
            out.push(format!("{g}: {widget} or “{design}” is missing"));
            continue;
        };
        if !close(a.w, n.w) {
            out.push(format!(
                "{widget} is {} px wide, the design's “{design}” {} px",
                a.w, n.w
            ));
        }
    }
    out
}

/// Which side of the canvas a control over the graph is held to (its distance from that side is the design's).
/// `Both`: it stretches with the canvas, held to both sides (the list of neighbours), so its distance from each is
/// compared and not its size: the app's canvas is the design's plus the window's 1 px border on each side.
#[derive(Clone, Copy, PartialEq)]
enum Side {
    Start,
    End,
    Both,
}

/// The controls over the graph, per golden: `(widget name, golden node name, horizontal side, vertical side, size
/// held)`, placed relative to the canvas ([`GRAPH_CANVASES`]), so a page whose header is taller still has them where
/// the design has them over its canvas. The focus bar's width follows its text (the node's name), so only its height.
const GRAPH_CONTROLS: &[(&str, &str, &str, Side, Side, bool)] = &[
    (
        "explorador-largo",
        "zoom",
        "zoom",
        Side::End,
        Side::Start,
        true,
    ),
    (
        "explorador-largo",
        "graph-focus-bar",
        "barra de foco",
        Side::Start,
        Side::Start,
        false,
    ),
    (
        "explorador-largo",
        "legenda",
        "legenda",
        Side::Start,
        Side::End,
        true,
    ),
    (
        "explorador-largo",
        "minimapa",
        "minimapa",
        Side::End,
        Side::End,
        true,
    ),
    (
        "explorador-estreito-480",
        "zoom",
        "zoom",
        Side::End,
        Side::End,
        true,
    ),
    (
        "explorador-estreito-480",
        "graph-legend-button",
        "legenda",
        Side::Start,
        Side::End,
        true,
    ),
    (
        "por-que-voce-acredita-nisso-largo",
        "zoom",
        "zoom",
        Side::End,
        Side::Start,
        true,
    ),
    // the graph's states (GRAPH_STATES): the list of neighbours and its button, the empty canvas's words, the narrow
    // focus bar, the "Why" page's picked node; each `-claro` twin the same
    (
        "explorador-lista-de-vizinhos-largo",
        "graph-list",
        "lista de vizinhos · painel",
        Side::Start,
        Side::Both,
        true,
    ),
    (
        "explorador-lista-de-vizinhos-largo",
        "graph-tools",
        "lista de vizinhos · botão (aberta)",
        Side::End,
        Side::Start,
        true,
    ),
    (
        "explorador-lista-de-vizinhos-largo",
        "zoom",
        "zoom",
        Side::End,
        Side::Start,
        true,
    ),
    (
        "explorador-lista-de-vizinhos-media-1024",
        "graph-list",
        "lista de vizinhos · painel",
        Side::Both,
        Side::Both,
        true,
    ),
    (
        "explorador-lista-de-vizinhos-media-1024",
        "graph-tools",
        "lista de vizinhos · botão (aberta)",
        Side::End,
        Side::Start,
        true,
    ),
    (
        "explorador-lista-de-vizinhos-media-1024",
        "zoom",
        "zoom",
        Side::End,
        Side::Start,
        true,
    ),
    (
        "explorador-lista-de-vizinhos-estreito-480",
        "graph-list",
        "lista de vizinhos · painel",
        Side::Both,
        Side::Both,
        true,
    ),
    (
        "explorador-lista-de-vizinhos-estreito-480",
        "graph-tools",
        "lista de vizinhos · botão (aberta)",
        Side::End,
        Side::End,
        true,
    ),
    (
        "explorador-lista-de-vizinhos-estreito-480",
        "zoom",
        "zoom",
        Side::End,
        Side::End,
        true,
    ),
    (
        "explorador-nada-em-foco-largo",
        "graph-status",
        "sem foco · Nada em foco",
        Side::Start,
        Side::Start,
        true,
    ),
    (
        "explorador-nada-em-foco-media-1024",
        "graph-status",
        "sem foco · Nada em foco",
        Side::Start,
        Side::Start,
        true,
    ),
    (
        "explorador-barra-de-foco-estreito-480",
        "graph-focus-bar",
        "barra de foco",
        Side::Start,
        Side::Start,
        false,
    ),
    (
        "explorador-barra-de-foco-estreito-480",
        "zoom",
        "zoom",
        Side::End,
        Side::End,
        true,
    ),
    (
        "explorador-barra-de-foco-estreito-480",
        "graph-tools",
        "lista de vizinhos · botão",
        Side::End,
        Side::End,
        true,
    ),
    (
        "explorador-barra-de-foco-estreito-480",
        "graph-legend-button",
        "legenda",
        Side::Start,
        Side::End,
        true,
    ),
    (
        "por-que-no-escolhido-e-traco-do-passo-largo",
        "zoom",
        "zoom",
        Side::End,
        Side::Start,
        true,
    ),
    (
        "por-que-no-escolhido-e-traco-do-passo-largo",
        "graph-tools",
        "lista de vizinhos · botão",
        Side::End,
        Side::Start,
        true,
    ),
    (
        "por-que-no-escolhido-e-traco-do-passo-largo",
        "graph-pick",
        "nó escolhido · cartão",
        Side::Start,
        Side::End,
        false,
    ),
    (
        "por-que-no-escolhido-e-traco-do-passo-media-1024",
        "zoom",
        "zoom",
        Side::End,
        Side::Start,
        true,
    ),
    (
        "por-que-no-escolhido-e-traco-do-passo-media-1024",
        "graph-tools",
        "lista de vizinhos · botão",
        Side::End,
        Side::Start,
        true,
    ),
    (
        "por-que-no-escolhido-e-traco-do-passo-media-1024",
        "graph-pick",
        "nó escolhido · cartão",
        Side::Start,
        Side::End,
        false,
    ),
    (
        "por-que-no-escolhido-e-traco-do-passo-estreito-480",
        "graph-tools",
        "lista de vizinhos · botão",
        Side::End,
        Side::End,
        true,
    ),
    (
        "por-que-no-escolhido-e-traco-do-passo-estreito-480",
        "graph-pick",
        "nó escolhido · cartão",
        Side::Start,
        Side::End,
        false,
    ),
    (
        "por-que-passo-clicado-largo",
        "zoom",
        "zoom",
        Side::End,
        Side::Start,
        true,
    ),
    (
        "por-que-passo-clicado-largo",
        "graph-tools",
        "lista de vizinhos · botão",
        Side::End,
        Side::Start,
        true,
    ),
    (
        "por-que-passo-clicado-media-1024",
        "zoom",
        "zoom",
        Side::End,
        Side::Start,
        true,
    ),
    (
        "por-que-passo-clicado-media-1024",
        "graph-tools",
        "lista de vizinhos · botão",
        Side::End,
        Side::Start,
        true,
    ),
];

/// The graph's canvas in each golden that has one, and whether what sits above it is fixed chrome (the Explorer's
/// bars) or depends on the data (the "Why" head wraps the fact's own words, which are not the design's).
const GRAPH_CANVASES: &[(&str, &str, bool)] = &[
    ("explorador-largo", "Grafo (canvas nativo, GSK)", true),
    (
        "explorador-estreito-480",
        "Grafo (canvas nativo, GSK)",
        true,
    ),
    (
        "por-que-voce-acredita-nisso-largo",
        "Grafo · caminho do porquê",
        false,
    ),
    (
        "por-que-passo-2-de-3-estreito-480",
        "Grafo · caminho do porquê",
        false,
    ),
    (
        "explorador-lista-de-vizinhos-largo",
        "Grafo (canvas nativo, GSK)",
        true,
    ),
    (
        "explorador-lista-de-vizinhos-media-1024",
        "Grafo (canvas nativo, GSK)",
        true,
    ),
    (
        "explorador-lista-de-vizinhos-estreito-480",
        "Grafo (canvas nativo, GSK)",
        true,
    ),
    (
        "explorador-nada-em-foco-largo",
        "Grafo (canvas nativo, GSK)",
        true,
    ),
    (
        "explorador-nada-em-foco-media-1024",
        "Grafo (canvas nativo, GSK)",
        true,
    ),
    (
        "explorador-barra-de-foco-estreito-480",
        "Grafo (canvas nativo, GSK)",
        true,
    ),
    (
        "por-que-no-escolhido-e-traco-do-passo-largo",
        "Grafo · caminho do porquê",
        false,
    ),
    (
        "por-que-no-escolhido-e-traco-do-passo-media-1024",
        "Grafo · caminho do porquê",
        false,
    ),
    (
        "por-que-no-escolhido-e-traco-do-passo-estreito-480",
        "Grafo · caminho do porquê",
        false,
    ),
    (
        "por-que-passo-clicado-largo",
        "Grafo · caminho do porquê",
        false,
    ),
    (
        "por-que-passo-clicado-media-1024",
        "Grafo · caminho do porquê",
        false,
    ),
];

/// The golden a `-claro` golden is the light twin of (the controls' places are the same in both themes).
fn dark_twin(golden: &str) -> String {
    golden.replacen("-claro", "", 1)
}

/// The graph against its golden: the canvas as wide and as tall as the design's, at its top where that is fixed (2 px
/// of the window's border), and every control
/// over it at the design's distance from the canvas's sides, with the design's size.
fn graph_frame_problems(shot: &Shot, golden: &str) -> Vec<String> {
    let twin = dark_twin(golden);
    let Some((_, design, fixed_top)) = GRAPH_CANVASES.iter().find(|(g, _, _)| *g == twin) else {
        return Vec::new();
    };
    let (_, nodes) = golden_nodes(golden);
    let node = |n: &str| nodes.iter().find(|(name, _)| name == n).map(|(_, r)| *r);
    let mut out = Vec::new();
    let (Some(gc), Some(c)) = (
        node(design),
        shot.geometry.get("graph-canvas").and_then(Rect::of),
    ) else {
        return vec![format!(
            "the graph canvas or the design's “{design}” is missing"
        )];
    };
    if (c.w - gc.w).abs() > 2.0 {
        out.push(format!(
            "the graph is {} px wide, the design's {} px",
            c.w, gc.w
        ));
    }
    // and where the design puts it: its height, and its top when what is above it does not depend on the data (the
    // filter bar on one line)
    if (*fixed_top && (c.y - (gc.y - 1.0)).abs() > 2.0) || (c.h - gc.h).abs() > 3.0 {
        out.push(format!(
            "the graph starts at y {} and is {} px tall, the design's at {} and {} px",
            c.y, c.h, gc.y, gc.h
        ));
    }
    for (_, widget, design, h, v, size) in GRAPH_CONTROLS.iter().filter(|c| c.0 == twin) {
        let (Some(g), Some(a)) = (node(design), shot.geometry.get(*widget).and_then(Rect::of))
        else {
            out.push(format!("{widget} or the design's “{design}” is missing"));
            continue;
        };
        // the distances from the sides it is held to, the app's and the design's
        let gaps = |side: Side, (a0, a1): (f64, f64), (c0, c1): (f64, f64)| match side {
            Side::Start => vec![a0 - c0],
            Side::End => vec![c1 - a1],
            Side::Both => vec![a0 - c0, c1 - a1],
        };
        let (ax, gx) = (
            gaps(*h, (a.x, a.x + a.w), (c.x, c.x + c.w)),
            gaps(*h, (g.x, g.x + g.w), (gc.x, gc.x + gc.w)),
        );
        let (ay, gy) = (
            gaps(*v, (a.y, a.y + a.h), (c.y, c.y + c.h)),
            gaps(*v, (g.y, g.y + g.h), (gc.y, gc.y + gc.h)),
        );
        let held = |a: &[f64], g: &[f64]| a.iter().zip(g).all(|(a, g)| close(*a, *g));
        let sized =
            (*v == Side::Both || close(a.h, g.h)) && (!size || *h == Side::Both || close(a.w, g.w));
        if !(held(&ax, &gx) && held(&ay, &gy) && sized) {
            out.push(format!(
                "{widget} is {a:?}, {ax:?} and {ay:?} px from the canvas's sides; the design's “{design}” is {g:?}, {gx:?} and {gy:?} px"
            ));
        }
    }
    out
}

/// The graph at any width: on screen, with nodes (the Explorer's focus among them), the ones drawn in full wholly
/// inside the canvas, none over another and none under a control; every control inside the canvas. The Explorer
/// (a focus) keeps "Sair do foco", its way back to the results, at every width.
fn graph_problems(shot: &Shot, focus: Option<&str>) -> Vec<String> {
    let mut out = Vec::new();
    let Some(c) = shot.geometry.get("graph-canvas").and_then(Rect::of) else {
        return vec!["the graph is not on screen".to_owned()];
    };
    if c.w < 200.0 || c.h < 200.0 {
        out.push(format!("the graph is only {}×{} px", c.w, c.h));
    }
    let nodes: Vec<(&String, Rect)> = shot
        .geometry
        .iter()
        .filter(|(n, _)| n.starts_with("nó · "))
        .filter_map(|(n, v)| Some((n, Rect::of(v)?)))
        .collect();
    if nodes.len() < 2 {
        out.push(format!("only {} node(s) drawn in full", nodes.len()));
    }
    if let Some(f) = focus {
        if !nodes.iter().any(|(n, _)| n.as_str() == format!("nó · {f}")) {
            out.push(format!("the focus “{f}” is not drawn in full"));
        }
        match shot.geometry.get("btn-leave-focus").and_then(Rect::of) {
            Some(b) if b.x >= c.x - 1.0 && b.x + b.w <= c.x + c.w + 1.0 => {}
            _ => out
                .push("no “Leave the focus” over the graph: no way back to the results".to_owned()),
        }
    }
    for (n, a) in &nodes {
        if a.x < c.x - 1.0
            || a.y < c.y - 1.0
            || a.x + a.w > c.x + c.w + 1.0
            || a.y + a.h > c.y + c.h + 1.0
        {
            out.push(format!("{n} {a:?} is cut by the edge of the graph {c:?}"));
        }
    }
    let over = |a: &Rect, b: &Rect| {
        a.x + 1.0 < b.x + b.w
            && b.x + 1.0 < a.x + a.w
            && a.y + 1.0 < b.y + b.h
            && b.y + 1.0 < a.y + a.h
    };
    for (i, (n, a)) in nodes.iter().enumerate() {
        for (m, b) in &nodes[i + 1..] {
            if over(a, b) {
                out.push(format!("{n} and {m} overlap"));
            }
        }
    }
    for control in [
        "zoom",
        "graph-list-toggle",
        "graph-focus-bar",
        "legenda",
        "minimapa",
        "graph-legend-button",
    ] {
        let Some(r) = shot.geometry.get(control).and_then(Rect::of) else {
            continue;
        };
        if r.x < c.x - 1.0
            || r.y < c.y - 1.0
            || r.x + r.w > c.x + c.w + 1.0
            || r.y + r.h > c.y + c.h + 1.0
        {
            out.push(format!("{control} {r:?} sticks out of the graph {c:?}"));
        }
        for (n, a) in &nodes {
            if over(a, &r) {
                out.push(format!("{n} is under {control}"));
            }
        }
    }
    // the "Why" path's steps: every number in the graph, off the near nodes and the controls, on its edge or tied
    // to it by a short line
    for (n, v) in shot
        .geometry
        .iter()
        .filter(|(n, _)| n.starts_with("passo "))
    {
        let Some(a) = Rect::of(v) else { continue };
        if a.x < c.x - 1.0
            || a.y < c.y - 1.0
            || a.x + a.w > c.x + c.w + 1.0
            || a.y + a.h > c.y + c.h + 1.0
        {
            out.push(format!("{n} {a:?} is cut by the edge of the graph {c:?}"));
        }
        for (m, b) in &nodes {
            if over(&a, b) {
                out.push(format!("{n} covers {m}"));
            }
        }
        for control in [
            "zoom",
            "graph-list-toggle",
            "legenda",
            "graph-legend-button",
        ] {
            if let Some(r) = shot.geometry.get(control).and_then(Rect::of) {
                if over(&a, &r) {
                    out.push(format!("{n} is under {control}"));
                }
            }
        }
        let far = v
            .get("longe")
            .and_then(serde_json::Value::as_f64)
            .unwrap_or(0.0);
        if far > 40.0 {
            out.push(format!("{n} is {far:.0} px from its edge"));
        }
    }
    out
}

/// The pixel numbers of a capture against its golden, written next to the capture with the difference map, and
/// what is wrong with them against the limits of `tests/pixel.toml`.
fn note_pixels(name: &str, shot: &Shot, golden: &str, limits: &Limits) -> (String, Option<String>) {
    let g = Image::load(&golden_dir().join(format!("{golden}.png"))).unwrap();
    let (d, map) = pixel::compare(&shot.image, &g);
    let _ = map.save(&out_dir().join(format!("{name}-diferenca.png")));
    let note = format!(
        "{name} vs {golden}: {:.2} % different, worst block {:.2} %, mean {:.4}{}",
        d.different * 100.0,
        d.worst_block * 100.0,
        pixel::mean_abs_diff(&shot.image, &g),
        if d.size_mismatch.is_some() {
            " (sizes differ)"
        } else {
            ""
        }
    );
    let (most, block) = limits.of(golden, shot.image.width);
    let problem = if d.size_mismatch.is_some() {
        Some(format!(
            "{golden}: the capture and the golden differ in size"
        ))
    } else if d.different > most || d.worst_block > block {
        Some(format!(
            "{golden}: {:.2} % of the pixels differ (limit {:.2} %), worst block {:.2} % (limit {:.2} %)",
            d.different * 100.0,
            most * 100.0,
            d.worst_block * 100.0,
            block * 100.0
        ))
    } else {
        None
    };
    (note, problem)
}

/// The pixel limits of TELAS §8.3, frozen in `tests/pixel.toml`: the plan's default (1.5 % of the pixels, 3 %
/// narrow, 8 % in the worst block) and, per golden, the numbers measured when its screen was approved, each with
/// its reason. Raising one needs a note in the commit.
struct Limits {
    different: f64,
    different_narrow: f64,
    block: f64,
    frozen: std::collections::HashMap<String, (f64, f64)>,
}

impl Limits {
    fn load() -> Limits {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/pixel.toml");
        let text =
            std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        Limits::parse(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
    }

    /// The small part of TOML the file uses: `[default]` with `key = number`, and `[frozen]` with
    /// `"golden" = [different, block]`; `#` starts a comment.
    fn parse(text: &str) -> Result<Limits, String> {
        let mut l = Limits {
            different: f64::NAN,
            different_narrow: f64::NAN,
            block: f64::NAN,
            frozen: Default::default(),
        };
        let mut section = String::new();
        for (i, raw) in text.lines().enumerate() {
            let line = raw.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            if let Some(name) = line.strip_prefix('[').and_then(|r| r.strip_suffix(']')) {
                section = name.trim().to_owned();
                continue;
            }
            let (key, value) = line
                .split_once('=')
                .ok_or_else(|| format!("line {}: no “=”", i + 1))?;
            let (key, value) = (key.trim().trim_matches('"'), value.trim());
            let number = |v: &str| {
                v.trim()
                    .parse::<f64>()
                    .map_err(|_| format!("line {}: “{v}” is not a number", i + 1))
            };
            match section.as_str() {
                "default" => match key {
                    "different" => l.different = number(value)?,
                    "different_narrow" => l.different_narrow = number(value)?,
                    "block" => l.block = number(value)?,
                    other => return Err(format!("line {}: unknown key {other}", i + 1)),
                },
                "frozen" => {
                    let pair = value
                        .strip_prefix('[')
                        .and_then(|r| r.strip_suffix(']'))
                        .and_then(|r| r.split_once(','))
                        .ok_or_else(|| format!("line {}: expected [different, block]", i + 1))?;
                    l.frozen
                        .insert(key.to_owned(), (number(pair.0)?, number(pair.1)?));
                }
                other => return Err(format!("line {}: unknown section {other}", i + 1)),
            }
        }
        if l.different.is_nan() || l.different_narrow.is_nan() || l.block.is_nan() {
            return Err("[default] needs different, different_narrow and block".into());
        }
        Ok(l)
    }

    /// `(share of different pixels, worst block)` allowed for a golden `width` px wide.
    fn of(&self, golden: &str, width: usize) -> (f64, f64) {
        self.frozen
            .get(golden)
            .copied()
            .unwrap_or(if width < pixel::NARROW_BELOW {
                (self.different_narrow, self.block)
            } else {
                (self.different, self.block)
            })
    }
}

/// The fontconfig file the app draws with: it must find Inter, the design's font, or every capture would be
/// measured in a fallback font of another width (the lab's is `~/.cache/mind-app/fontes/fonts.conf`).
fn fonts() -> PathBuf {
    let conf = std::env::var_os("FONTCONFIG_FILE").map(PathBuf::from).unwrap_or_else(|| {
        panic!("set FONTCONFIG_FILE to a fontconfig file that finds Inter (the lab's: ~/.cache/mind-app/fontes/fonts.conf)")
    });
    let out = Command::new("fc-match")
        .args(["-f", "%{family}", "Inter"])
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("FONTCONFIG_FILE", &conf)
        .output()
        .expect("fc-match runs");
    let family = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(
        family.split(',').any(|f| f.trim() == "Inter"),
        "{} does not find Inter (fc-match gives “{family}”)",
        conf.display()
    );
    conf
}

#[test]
#[ignore = "needs a virtual display and the app built: see the module's note"]
fn display_every_screen_keeps_its_window_at_every_width() {
    let w = imported_world();
    let fact = a_fact(&w);
    let mut problems = Vec::new();
    for s in screens(&fact).into_iter().filter(|s| wanted(s.name)) {
        for width in WIDTHS {
            let height = if width < 700 { 860 } else { 930 };
            let name = format!("{}-{width}", s.name);
            let shot = shoot(&w, &name, width, height, &s.args);
            problems.extend(
                fit_problems(&shot, width, height)
                    .into_iter()
                    .map(|p| format!("{name}: {p}")),
            );
            let graph = match s.name {
                "explorer" => Some(Some("Farol")),
                "why" => Some(None),
                _ => None,
            };
            if let Some(focus) = graph {
                problems.extend(
                    graph_problems(&shot, focus)
                        .into_iter()
                        .map(|p| format!("{name}: {p}")),
                );
            }
            // the narrow "Why" walks its steps from the foot of the window: always in view
            if s.name == "why" && width < 700 {
                match shot.geometry.get("why-pager").and_then(Rect::of) {
                    Some(r) if r.y + r.h <= f64::from(height) + 1.0 && r.y >= 0.0 => {}
                    r => problems.push(format!("{name}: the steps' pager is out of view ({r:?})")),
                }
            }
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

#[test]
#[ignore = "needs a virtual display and the app built: see the module's note"]
fn display_the_frame_of_every_screen_matches_its_golden_within_one_pixel() {
    let limits = Limits::load();
    let w = imported_world();
    let fact = a_fact(&w);
    let mut problems = Vec::new();
    let mut notes = Vec::new();
    for s in screens(&fact).into_iter().filter(|s| wanted(s.name)) {
        for (golden, anchors) in [(s.wide, &WIDE_ANCHORS[..]), (s.narrow, &NARROW_ANCHORS[..])] {
            let (frame, _) = golden_nodes(golden);
            let name = format!("{}-ouro-{golden}", s.name);
            let shot = shoot(&w, &name, frame.w as u32, frame.h as u32, &s.args);
            problems.extend(
                geometry_problems(&shot, golden, anchors)
                    .into_iter()
                    .chain(graph_frame_problems(&shot, golden))
                    .map(|p| format!("{name}: {p}")),
            );
            let (note, problem) = note_pixels(&name, &shot, golden, &limits);
            notes.push(note);
            problems.extend(problem.map(|p| format!("{name}: {p}")));
        }
    }
    let _ = std::fs::write(out_dir().join("pixels.txt"), notes.join("\n") + "\n");
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

/// The graph's states drawn in their own frames ("Explorador": the list of neighbours, nothing in focus, the narrow
/// focus bar; "Por quê": the picked node and the step's line to its edge, a step clicked), dark and light: the golden,
/// the window's size, and how the test reaches the state (the Explorer's or the "Why" page's arguments, a click on a
/// named button, a node picked or a step clicked through `KALANGO_MIND_TEST_GRAFO`).
struct GraphState {
    golden: String,
    width: u32,
    height: u32,
    why: bool,
    hook: Option<(&'static str, &'static str)>,
}

/// The node of the corpus's "Why" graph the captures pick (on the belief's path, as the design's "Marina Duarte"),
/// and "Farol" dragged up to it, as a person can: the first step's word no longer fits on their short edge and sits
/// beside it, tied to it by its trace (the design's "traço do passo").
const PICKED: &str = "no:Bruno Siqueira;perto:Farol";

fn graph_states() -> Vec<GraphState> {
    let mut out = Vec::new();
    for light in [false, true] {
        let theme = if light { "-claro" } else { "" };
        let mut add =
            |frame: &str, size: &str, why: bool, hook: Option<(&'static str, &'static str)>| {
                let (width, height) = match size {
                    "largo" => (1640, 930),
                    "media-1024" => (1024, 930),
                    _ => (480, 860),
                };
                out.push(GraphState {
                    golden: format!("{frame}{theme}-{size}"),
                    width,
                    height,
                    why,
                    hook,
                });
            };
        let list = Some(("KALANGO_MIND_TEST_CLICK", "graph-list-toggle"));
        let leave = Some(("KALANGO_MIND_TEST_CLICK", "btn-leave-focus"));
        let pick = Some(("KALANGO_MIND_TEST_GRAFO", PICKED));
        let step = Some(("KALANGO_MIND_TEST_GRAFO", "passo:2"));
        for size in ["largo", "media-1024", "estreito-480"] {
            add("explorador-lista-de-vizinhos", size, false, list);
        }
        for size in ["largo", "media-1024"] {
            add("explorador-nada-em-foco", size, false, leave);
        }
        add("explorador-barra-de-foco", "estreito-480", false, None);
        for size in ["largo", "media-1024", "estreito-480"] {
            add("por-que-no-escolhido-e-traco-do-passo", size, true, pick);
        }
        for size in ["largo", "media-1024"] {
            add("por-que-passo-clicado", size, true, step);
        }
    }
    out
}

/// What the state itself shows, beyond the frame's places: the list open with its rows, the empty canvas's words
/// (where the results are: the column beside it, or the "Lista" tab), the picked node's card, the clicked step's card
/// lit in the accent (its 2 px outline) and in view.
fn graph_state_problems(shot: &Shot, s: &GraphState) -> Vec<String> {
    let mut out = Vec::new();
    let text = |name: &str| {
        shot.geometry
            .get(name)
            .and_then(|v| v.get("text"))
            .and_then(|t| t.as_str())
            .map(str::to_owned)
    };
    let frame = dark_twin(&s.golden);
    if frame.starts_with("explorador-lista-de-vizinhos") {
        match text("graph-list-title") {
            Some(t) if t == "Vizinhos de Farol" => {}
            t => out.push(format!(
                "the list's title is {t:?}, not “Vizinhos de Farol”"
            )),
        }
        if text("graph-list-count").is_none_or(|t| t.parse::<u32>().is_err()) {
            out.push("the list's count is missing".into());
        }
        let keys = shot.geometry.contains_key("graph-list-keys");
        if keys != (s.width >= 700) {
            out.push(format!("the keys under the list are shown: {keys}"));
        }
        out.extend(covered_problems(shot, s.width));
    }
    if frame.starts_with("explorador-nada-em-foco") {
        let wanted = if s.width >= 1340 {
            "Escolha um resultado na lista para ver o que está em volta dele."
        } else {
            "Escolha um resultado na aba Lista para ver o que está em volta dele."
        };
        if text("graph-status-title").as_deref() != Some("Nada em foco")
            || text("graph-status-text").as_deref() != Some(wanted)
        {
            out.push(format!(
                "the empty canvas says {:?} / {:?}, not “Nada em foco” / “{wanted}”",
                text("graph-status-title"),
                text("graph-status-text")
            ));
        }
    }
    if frame.starts_with("por-que-no-escolhido") {
        if text("graph-pick-name").as_deref() != Some("Bruno Siqueira") {
            out.push(format!(
                "the picked node's card names {:?}",
                text("graph-pick-name")
            ));
        }
        // a step's word beside its edge, and the trace that ties it there: its dot on the edge, the word at most
        // 40 px from it (and not on it)
        let dots: Vec<&String> = shot
            .geometry
            .keys()
            .filter(|n| n.starts_with("traço do passo "))
            .collect();
        if dots.is_empty() {
            out.push("no step's word is tied to its edge by a trace".into());
        }
        for dot in dots {
            let word = dot.replacen("traço do ", "", 1);
            let far = shot
                .geometry
                .get(&word)
                .and_then(|v| v.get("longe"))
                .and_then(serde_json::Value::as_f64);
            if !far.is_some_and(|f| f > 0.0 && f <= 40.0) {
                out.push(format!("{dot}: its word is {far:?} px from the edge"));
            }
        }
        out.extend(dot_problems(shot, "Bruno Siqueira"));
    }
    if frame.starts_with("por-que") {
        out.extend(inspector_problems(shot, s));
    }
    if frame.starts_with("por-que-passo-clicado") {
        match shot.geometry.get("why-step-2").and_then(Rect::of) {
            Some(r) if r.y >= 0.0 && r.y + r.h <= f64::from(s.height) => {
                // the outline: the card's left edge (its first pixels: the window's 1 px may shift it), half way down,
                // in the accent (dark #A5A1E2, light #34CB79)
                let accent: [u8; 3] = if s.golden.contains("-claro") {
                    [0x34, 0xCB, 0x79]
                } else {
                    [0xA5, 0xA1, 0xE2]
                };
                let y = (r.y + r.h / 2.0) as usize;
                let edge: Vec<&[u8]> = (0..3)
                    .map(|d| {
                        let i = (y * shot.image.width + r.x as usize + d) * 4;
                        &shot.image.rgba[i..i + 3]
                    })
                    .collect();
                let lit = |px: &&[u8]| px.iter().zip(accent).all(|(a, b)| a.abs_diff(b) <= 24);
                if !edge.iter().any(lit) {
                    out.push(format!(
                        "the clicked step's card is not lit at its edge ({edge:?})"
                    ));
                }
            }
            r => out.push(format!("the clicked step's card is not in view ({r:?})")),
        }
    }
    out
}

/// The trace's dots (7 px) on their edges, clear of every node drawn in full, and of the picked node's ring (4 px out
/// of it, 1 more for the eye): a dot on a node or touching the ring does not show which line the word belongs to.
fn dot_problems(shot: &Shot, picked: &str) -> Vec<String> {
    let nodes: Vec<(&String, Rect)> = shot
        .geometry
        .iter()
        .filter(|(n, _)| n.starts_with("nó · "))
        .filter_map(|(n, v)| Some((n, Rect::of(v)?)))
        .collect();
    let mut out = Vec::new();
    for (name, v) in shot
        .geometry
        .iter()
        .filter(|(n, _)| n.starts_with("traço do passo "))
    {
        let (Some(x), Some(y)) = (v["x"].as_f64(), v["y"].as_f64()) else {
            continue;
        };
        let (x0, y0, x1, y1) = (x - 3.5, y - 3.5, x + 3.5, y + 3.5);
        for (n, r) in &nodes {
            let out_by = if n.as_str() == format!("nó · {picked}") {
                5.0
            } else {
                0.0
            };
            if x0 < r.x + r.w + out_by
                && r.x - out_by < x1
                && y0 < r.y + r.h + out_by
                && r.y - out_by < y1
            {
                out.push(format!(
                    "{name} at ({x:.1}, {y:.1}) touches {n} {r:?}{}",
                    if out_by > 0.0 { " or its ring" } else { "" }
                ));
            }
        }
    }
    out
}

/// Beside the open list (1 340 px and up) the legend and the minimap stay in view; a list over the whole canvas
/// (narrower) covers them: none of them is drawn, not even a strip of the minimap beside the list.
fn covered_problems(shot: &Shot, width: u32) -> Vec<String> {
    let beside = width >= 1340;
    let mut out = Vec::new();
    for (name, wanted) in [
        ("minimapa", beside),
        ("legenda", beside),
        ("graph-legend-button", false),
    ] {
        if shot.geometry.contains_key(name) != wanted {
            out.push(format!(
                "with the list open at {width} px, {name} is {}",
                if wanted { "missing" } else { "drawn" }
            ));
        }
    }
    out
}

/// The "Why" page's inspector ("O que pesou na confiança"): side by side with the path (700 px and up), at the
/// design's place and width in every state, a step clicked or not (it does not scroll with the path); narrow, under
/// the graph, as wide as the head.
fn inspector_problems(shot: &Shot, s: &GraphState) -> Vec<String> {
    let Some(a) = shot.geometry.get("why-weighed").and_then(Rect::of) else {
        return vec!["the inspector (why-weighed) is not in the geometry".into()];
    };
    if s.width < 700 {
        let (Some(c), Some(h)) = (
            shot.geometry.get("graph-canvas").and_then(Rect::of),
            shot.geometry.get("why-head").and_then(Rect::of),
        ) else {
            return vec!["the graph or the head is missing".into()];
        };
        if a.y < c.y + c.h || !close(a.x, h.x) || !close(a.w, h.w) {
            return vec![format!(
                "narrow, the inspector is {a:?}: not under the graph {c:?} as wide as the head {h:?}"
            )];
        }
        return Vec::new();
    }
    let (_, nodes) = golden_nodes(&s.golden);
    let Some(g) = nodes
        .iter()
        .find(|(n, _)| n == "o que pesou")
        .map(|(_, r)| *r)
    else {
        return vec![format!("{} has no node “o que pesou”", s.golden)];
    };
    let e = expected(g, Edge::Start, Edge::Start);
    if !(close(a.x, e.x) && close(a.y, e.y) && close(a.w, e.w)) {
        return vec![format!(
            "the inspector is {a:?}, the design's “o que pesou” at {e:?} (±1 px, its height is the data's)"
        )];
    }
    Vec::new()
}

#[test]
#[ignore = "needs a virtual display and the app built: see the module's note"]
fn display_the_graph_states_match_their_frames() {
    if !wanted("graph-states") {
        return;
    }
    let limits = Limits::load();
    let w = imported_world();
    let fact = a_fact(&w);
    let mut problems = Vec::new();
    let mut notes = Vec::new();
    for s in graph_states() {
        let args: Vec<String> = if s.why {
            ["--section", "why", "--fact", fact.as_str()]
                .map(str::to_owned)
                .to_vec()
        } else {
            ["--section", "explorer", "--search", "Farol"]
                .map(str::to_owned)
                .to_vec()
        };
        let mut env: Vec<(&str, std::ffi::OsString)> = Vec::new();
        if s.golden.contains("-claro") {
            env.push(("KALANGO_MIND_TEMA", "claro".into()));
        }
        if let Some((k, v)) = s.hook {
            env.push((k, v.into()));
        }
        // a step clicked lights its card for 1,3 s from 500 ms before the capture: the capture waits for the data
        env.push(("KALANGO_MIND_CAPTURA_MS", "2500".into()));
        let name = format!("estado-{}", s.golden);
        let shot = shoot_with(&w, &name, s.width, s.height, &args, &env);
        problems.extend(
            fit_problems(&shot, s.width, s.height)
                .into_iter()
                .chain(graph_frame_problems(&shot, &s.golden))
                .chain(graph_state_problems(&shot, &s))
                // the "Why" graph as everywhere: nodes apart, off the controls, each step's word near its edge
                .chain(if s.why {
                    graph_problems(&shot, None)
                } else {
                    Vec::new()
                })
                .map(|p| format!("{name}: {p}")),
        );
        let (note, problem) = note_pixels(&name, &shot, &s.golden, &limits);
        notes.push(note);
        problems.extend(problem.map(|p| format!("{name}: {p}")));
    }
    let _ = std::fs::write(
        out_dir().join("pixels-estados.txt"),
        notes.join("\n") + "\n",
    );
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

#[test]
#[ignore = "needs a virtual display and the app built: see the module's note"]
fn display_the_first_use_fits_and_matches_its_frame() {
    if !wanted("first-use") {
        return;
    }
    let limits = Limits::load();
    let mut w = World::new();
    w.start();
    let mut problems = Vec::new();
    let mut notes = Vec::new();
    for width in WIDTHS {
        let height = if width < 700 { 860 } else { 930 };
        let name = format!("first-use-{width}");
        let shot = shoot(&w, &name, width, height, &[]);
        problems.extend(
            fit_problems(&shot, width, height)
                .into_iter()
                .map(|p| format!("{name}: {p}")),
        );
    }
    for (golden, anchors) in [
        ("primeiro-uso-largo", &WIDE_ANCHORS[..]),
        ("primeiro-uso-estreito-480", &NARROW_ANCHORS[..]),
    ] {
        let (frame, _) = golden_nodes(golden);
        let name = format!("first-use-ouro-{golden}");
        let shot = shoot(&w, &name, frame.w as u32, frame.h as u32, &[]);
        problems.extend(
            geometry_problems(&shot, golden, anchors)
                .into_iter()
                .map(|p| format!("{name}: {p}")),
        );
        let (note, problem) = note_pixels(&name, &shot, golden, &limits);
        notes.push(note);
        problems.extend(problem.map(|p| format!("{name}: {p}")));
    }
    let _ = std::fs::write(
        out_dir().join("pixels-primeiro-uso.txt"),
        notes.join("\n") + "\n",
    );
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

/// "Ver o registro" on the engine-off banner (a click on the button, which is the app's action `show-log`;
/// docs/TELAS.md §5.4): with the engine never run here, the toast says so and nothing opens; with a journal that cannot
/// be read, the toast says that instead; with the engine started through its socket (its lines only in the person's
/// journal, newer than the window's file), the journal's lines open, written to a private file beside the window's;
/// with the window's own start the newest, its file opens. What opens is the person's app for logs (GIO's default, as
/// on KalangoOS the Editor), here a script that writes down the path it was given. The engine is off for the app: its
/// runtime folder has no socket and there is no `kalango-knowd` for it to start. The banner keeps its place.
#[test]
#[ignore = "needs a virtual display and the app built: see the module's note"]
fn display_see_the_log_shows_the_journal_or_the_windows_file_and_says_when_there_is_none() {
    if !wanted("log") {
        return;
    }
    test_build_app();
    use std::os::unix::fs::PermissionsExt;
    let w = World::new();
    let base = w.data.parent().unwrap().to_path_buf();
    let home = base.join("h");
    let logs = w.data.join("kalango/mind/logs");
    let fake = base.join("bin");
    let off = base.join("run-off");
    let apps = w.data.join("applications");
    let opened = base.join("opened.txt");
    let calls = base.join("journalctl-calls.txt");
    for d in [&fake, &off, &apps, &home.join("config")] {
        std::fs::create_dir_all(d).unwrap();
    }
    let _ = std::fs::remove_dir_all(&logs);
    // the person's app for logs: writes down what it was asked to open
    let viewer = fake.join("viewer");
    std::fs::write(
        &viewer,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$1\" >> '{}'\n",
            opened.display()
        ),
    )
    .unwrap();
    std::fs::write(
        apps.join("mind-test-viewer.desktop"),
        format!(
            "[Desktop Entry]\nType=Application\nName=Mind test viewer\nExec={} %f\nMimeType=text/x-log;text/plain;\nNoDisplay=true\n",
            viewer.display()
        ),
    )
    .unwrap();
    std::fs::write(
        home.join("config/mimeapps.list"),
        "[Default Applications]\ntext/x-log=mind-test-viewer.desktop\ntext/plain=mind-test-viewer.desktop\n",
    )
    .unwrap();
    // the person's journal: `newest` (µs since 1970, empty for none) and two lines of the service and its background
    // work; "-": no journalctl at all (a system without the systemd journal)
    let journal = |newest: &str| {
        if newest == "-" {
            let _ = std::fs::remove_file(fake.join("journalctl"));
            return;
        }
        let lines = "2026-12-11T09:00:00-0300 kalango-knowd[41]: kalango-knowd: listening\n\
             2026-12-11T09:00:02-0300 kalango-knowd[52]: kalango-knowd: trabalho de fundo vault import terminou em 1 s\n";
        let body = match newest {
            "" => ":".to_owned(),
            n => format!(
                "case \"$*\" in *json*) printf '%s' '{{\"__REALTIME_TIMESTAMP\":\"{n}\"}}\n';; *) printf '%s' '{lines}';; esac"
            ),
        };
        std::fs::write(
            fake.join("journalctl"),
            format!("#!/bin/sh\necho \"$*\" >> '{}'\n{body}\n", calls.display()),
        )
        .unwrap();
    };
    let run = |name: &str| {
        for f in [&viewer, &fake.join("journalctl")] {
            if f.exists() {
                std::fs::set_permissions(f, std::fs::Permissions::from_mode(0o700)).unwrap();
            }
        }
        let _ = std::fs::remove_file(&opened);
        // (without the test's journalctl, nothing else on the PATH: not the machine's own either)
        let path = if fake.join("journalctl").exists() {
            std::ffi::OsString::from(format!("{}:/usr/bin:/bin", fake.display()))
        } else {
            fake.clone().into_os_string()
        };
        let shot = shoot_with(
            &w,
            name,
            1024,
            860,
            &[],
            &[
                ("PATH", path),
                ("XDG_RUNTIME_DIR", off.clone().into()),
                ("KALANGO_MIND_KNOWD", base.join("sem-motor").into()),
                ("KALANGO_MIND_TEST_CLICK", "btn-log".into()),
                // (the click, the worker, up to two journalctl runs and the viewer, before the capture: room for a
                // loaded machine, and still within the toast's 4 s, which starts after the window does)
                ("KALANGO_MIND_CAPTURA_MS", "3500".into()),
            ],
        );
        // the app the launcher started may write a moment after the window closed
        let started = Instant::now();
        while !opened.exists() && started.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(100));
        }
        let toast = shot
            .geometry
            .get("toast-text")
            .and_then(|t| t.get("text"))
            .and_then(|t| t.as_str())
            .unwrap_or("")
            .to_string();
        let what = std::fs::read_to_string(&opened).unwrap_or_default();
        (shot, toast, what)
    };
    let mut problems = Vec::new();
    let snapshot = logs.join("knowd-journal.log");
    let file = logs.join("knowd.log");
    // the banner and its button where the engine-off banner always is (the same in every case)
    let mut banner: Option<Rect> = None;
    let mut check_banner = |name: &str, shot: &Shot, problems: &mut Vec<String>| {
        problems.extend(
            fit_problems(shot, 1024, 860)
                .into_iter()
                .map(|p| format!("{name}: {p}")),
        );
        match shot.geometry.get("btn-log").and_then(Rect::of) {
            None => problems.push(format!(
                "{name}: no \"Ver o registro\" button on the screen"
            )),
            Some(r) => match banner {
                None => banner = Some(r),
                Some(b)
                    if close(b.x, r.x) && close(b.y, r.y) && close(b.w, r.w) && close(b.h, r.h) => {
                }
                Some(b) => problems.push(format!("{name}: the button moved: {r:?}, before {b:?}")),
            },
        }
    };

    // 1. the engine never ran on this account: no file, nothing in the journal
    journal("");
    let (shot, toast, what) = run("log-none");
    check_banner("log-none", &shot, &mut problems);
    if toast != "Ainda não há registro do motor nesta conta." {
        problems.push(format!("log-none: the toast says {toast:?}"));
    }
    if !what.is_empty() || snapshot.exists() {
        problems.push(format!("log-none: something opened ({what:?})"));
    }

    // 2. no journal to read (no journalctl): said, not taken for "no log"
    journal("-");
    let (shot, toast, what) = run("log-no-journal");
    check_banner("log-no-journal", &shot, &mut problems);
    if !toast
        .starts_with("Não consegui ler o registro do motor: não consegui ler o diário do sistema")
        || !toast.contains("journalctl")
    {
        problems.push(format!("log-no-journal: the toast says {toast:?}"));
    }
    if !what.is_empty() {
        problems.push(format!("log-no-journal: something opened ({what:?})"));
    }

    // 3. started through its socket: only the journal has lines (its newest is now)
    let now_us = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_micros()
        .to_string();
    journal(&now_us);
    let _ = std::fs::remove_file(&calls);
    let (shot, toast, what) = run("log-journal");
    check_banner("log-journal", &shot, &mut problems);
    let text = std::fs::read_to_string(&snapshot).unwrap_or_default();
    let mode = std::fs::metadata(&snapshot)
        .map(|m| m.permissions().mode() & 0o777)
        .unwrap_or(0);
    let dir_mode = std::fs::metadata(&logs)
        .map(|m| m.permissions().mode() & 0o777)
        .unwrap_or(0);
    if what.trim() != snapshot.display().to_string() {
        problems.push(format!(
            "log-journal: opened {what:?}, not {}",
            snapshot.display()
        ));
    }
    if !text.starts_with("# journalctl --user")
        || !text.contains("trabalho de fundo vault import")
        || mode != 0o600
        || dir_mode != 0o700
    {
        problems.push(format!(
            "log-journal: the journal's copy (mode {mode:o}, folder {dir_mode:o}) is {text:?}"
        ));
    }
    if !toast.is_empty() {
        problems.push(format!("log-journal: a toast came with it: {toast:?}"));
    }
    let asked = std::fs::read_to_string(&calls).unwrap_or_default();
    if asked.is_empty()
        || !asked.lines().all(|l| {
            l.starts_with(
            "--user --no-pager --quiet -u kalango-knowd.service -u kalango-conhecimento-*.scope",
        )
        })
    {
        problems.push(format!("log-journal: journalctl was asked {asked:?}"));
    }

    // 4. the window started it since: its file is newer than the journal's newest line
    std::fs::create_dir_all(&logs).unwrap();
    std::fs::write(
        &file,
        "--- 2026-12-11T12:00:00Z kalango-knowd ligado pela janela do Kalango Mind\n",
    )
    .unwrap();
    journal("1000000");
    let (shot, toast, what) = run("log-file");
    check_banner("log-file", &shot, &mut problems);
    if what.trim() != file.display().to_string() {
        problems.push(format!("log-file: opened {what:?}, not {}", file.display()));
    }
    if !toast.is_empty() {
        problems.push(format!("log-file: a toast came with it: {toast:?}"));
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

/// "Salvar a exportação" as the session's tests ask for it (the app's action `export-json`), sent while the engine is
/// still off: the Forget page opens with "JSON" on, and the save dialog opens by itself once the engine is up (started
/// here 3 s after the app, as the socket would start it; the app sees it at its next look, every 1 s here). Here the
/// dialog is GTK's own (no session bus, no portal); on KalangoOS it is the system's (the ISO's tests).
#[test]
#[ignore = "needs a virtual display and the app built: see the module's note"]
fn display_export_json_waits_for_the_engine_and_opens_the_save_dialog() {
    if !wanted("export-json") {
        return;
    }
    test_build_app();
    let w = World::new();
    let (run, data) = (w.run.clone(), w.data.clone());
    let late = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(3));
        // only what this test gives it (no variable of the person's session reaches it)
        let home = data.parent().unwrap().join("h");
        Command::new(bin("kalango-knowd"))
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", home)
            .env("XDG_RUNTIME_DIR", run)
            .env("XDG_DATA_HOME", data)
            .env("KALANGO_KNOWD_WATCH", "0")
            .env("KALANGO_KNOWD_IDLE_SECS", "60")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap()
    });
    let shot = shoot_with(
        &w,
        "export-json",
        1024,
        860,
        &[],
        &[
            ("KALANGO_MIND_TEST_ACTION", "export-json".into()),
            ("KALANGO_MIND_SONDA_S", "1".into()),
            ("KALANGO_MIND_CAPTURA_MS", "8000".into()),
        ],
    );
    let mut engine = late.join().unwrap();
    let _ = engine.kill();
    let _ = engine.wait();
    let mut problems: Vec<String> = fit_problems(&shot, 1024, 860);
    let json_on = shot
        .geometry
        .get("format-json")
        .and_then(|t| t.get("active"))
        .and_then(serde_json::Value::as_bool);
    if json_on != Some(true) {
        problems.push(format!(
            "the Forget page with \"JSON\" on is not what shows: {json_on:?}"
        ));
    }
    let windows: Vec<&str> = shot
        .geometry
        .get("windows")
        .and_then(serde_json::Value::as_array)
        .map(|a| a.iter().filter_map(serde_json::Value::as_str).collect())
        .unwrap_or_default();
    if windows != ["Salvar a exportação JSON"] {
        problems.push(format!(
            "the save dialog did not open: the other windows are {windows:?}"
        ));
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

// ---- the checks themselves, without a display

fn shot_of(width: usize, height: usize, rects: &[(&str, f64, f64, f64, f64)]) -> Shot {
    let mut geometry = Geometry::new();
    for (n, x, y, w, h) in rects {
        geometry.insert(
            (*n).to_owned(),
            serde_json::json!({"x": x, "y": y, "w": w, "h": h}),
        );
    }
    Shot {
        image: Image {
            width,
            height,
            rgba: vec![0; width * height * 4],
        },
        geometry,
    }
}

#[test]
fn an_inspector_scrolled_with_the_path_is_caught_in_every_why_state() {
    // every "Why" state of the checks, the step clicked or not, at its own size (the captures' numbers)
    for s in graph_states().into_iter().filter(|s| s.why) {
        let (w, h) = (s.width as usize, s.height as usize);
        let shot = |inspector: (f64, f64, f64, f64)| {
            shot_of(
                w,
                h,
                &[
                    (
                        "why-weighed",
                        inspector.0,
                        inspector.1,
                        inspector.2,
                        inspector.3,
                    ),
                    ("why-head", 10.0, 48.0, 458.0, 110.0),
                    ("graph-canvas", 10.0, 170.0, 458.0, 489.0),
                ],
            )
        };
        let (fine, scrolled) = if s.width < 700 {
            // narrow: under the graph, as wide as the head; one over the graph is not
            (
                shot((10.0, 812.0, 458.0, 179.0)),
                shot((10.0, 400.0, 458.0, 179.0)),
            )
        } else {
            // side by side: the design's “o que pesou” (x 653, y 49) less the window's 1 px border; the 1 024 px
            // step clicked moved it up with the path (y −20) before the path scrolled on its own
            let x = if s.width == 1024 { 652.0 } else { 1268.0 };
            (
                shot((x, 48.0, 360.0, 193.0)),
                shot((x, -20.0, 360.0, 193.0)),
            )
        };
        assert!(
            inspector_problems(&fine, &s).is_empty(),
            "{}: {:?}",
            s.golden,
            inspector_problems(&fine, &s)
        );
        assert_eq!(inspector_problems(&scrolled, &s).len(), 1, "{}", s.golden);
        // and the state's check runs it
        let p = graph_state_problems(&scrolled, &s);
        assert!(
            p.iter().any(|p| p.contains("inspector")),
            "{}: {p:?}",
            s.golden
        );
    }
}

#[test]
fn a_step_dot_on_a_node_or_touching_the_picked_ones_ring_is_caught() {
    // the captures before the dot kept clear of the ring: on the wide window it touched Bruno's ring, on the narrow
    // one it sat on Bruno himself
    let shot = |dot: (f64, f64), bruno: (f64, f64)| {
        shot_of(
            1640,
            930,
            &[
                ("traço do passo 1", dot.0, dot.1, 0.0, 0.0),
                ("nó · Bruno Siqueira", bruno.0, bruno.1, 132.0, 33.0),
                ("nó · Farol", 429.5, 535.7, 76.0, 33.0),
            ],
        )
    };
    let touching = dot_problems(&shot((539.5, 560.9), (545.5, 535.7)), "Bruno Siqueira");
    assert!(
        touching.len() == 1 && touching[0].contains("ring"),
        "{touching:?}"
    );
    let on = dot_problems(&shot((212.6, 426.1), (109.1, 416.2)), "Bruno Siqueira");
    assert_eq!(on.len(), 1, "{on:?}");
    // in the middle of the line between Farol and Bruno, clear of both
    assert!(dot_problems(&shot((522.2, 560.4), (545.5, 535.7)), "Bruno Siqueira").is_empty());
}

#[test]
fn a_minimap_or_legend_beside_a_list_over_the_canvas_is_caught() {
    let geometry = |names: &[&str]| {
        let rects: Vec<(&str, f64, f64, f64, f64)> =
            names.iter().map(|n| (*n, 0.0, 0.0, 10.0, 10.0)).collect();
        shot_of(1024, 930, &rects)
    };
    // 1 024 px: the list covers the canvas, nothing of the minimap or the legend shows
    assert!(covered_problems(&geometry(&["graph-list"]), 1024).is_empty());
    for drawn in ["minimapa", "legenda", "graph-legend-button"] {
        let p = covered_problems(&geometry(&["graph-list", drawn]), 1024);
        assert!(p.len() == 1 && p[0].contains(drawn), "{p:?}");
    }
    // 1 640 px: beside the list, both stay
    assert!(covered_problems(&geometry(&["graph-list", "minimapa", "legenda"]), 1640).is_empty());
    assert_eq!(covered_problems(&geometry(&["graph-list"]), 1640).len(), 2);
    // and the lists' states run it
    for s in graph_states()
        .into_iter()
        .filter(|s| s.golden.starts_with("explorador-lista-de-vizinhos") && s.width == 1024)
    {
        let p = graph_state_problems(&geometry(&["graph-list", "minimapa"]), &s);
        assert!(p.iter().any(|p| p.contains("minimapa")), "{p:?}");
    }
}

#[test]
fn a_grown_window_and_a_widget_out_of_it_are_caught() {
    let fine = shot_of(
        480,
        860,
        &[("a", 0.0, 0.0, 480.0, 10.0), ("b", -0.5, 0.0, 481.0, 5.0)],
    );
    assert!(fit_problems(&fine, 480, 860).is_empty());
    let grown = shot_of(512, 860, &[]);
    assert_eq!(fit_problems(&grown, 480, 860).len(), 1);
    let out = shot_of(480, 860, &[("panel", 200.0, 0.0, 300.0, 10.0)]);
    let p = fit_problems(&out, 480, 860);
    assert!(p.len() == 1 && p[0].starts_with("panel"), "{p:?}");
}

#[test]
fn a_graph_with_nodes_over_each_other_or_under_a_control_is_caught() {
    let fine = shot_of(
        1640,
        930,
        &[
            ("graph-canvas", 356.0, 121.0, 904.0, 799.0),
            ("zoom", 1214.0, 133.0, 36.0, 97.0),
            ("btn-leave-focus", 700.0, 140.0, 90.0, 24.0),
            ("nó · Farol", 700.0, 400.0, 90.0, 30.0),
            ("nó · Orla", 820.0, 400.0, 90.0, 30.0),
            ("nó de contexto · Recife", 1200.0, 140.0, 90.0, 30.0),
        ],
    );
    assert!(graph_problems(&fine, Some("Farol")).is_empty());
    assert_eq!(graph_problems(&fine, Some("Maré")).len(), 1);
    let piled = shot_of(
        1640,
        930,
        &[
            ("graph-canvas", 356.0, 121.0, 904.0, 799.0),
            ("zoom", 1214.0, 133.0, 36.0, 97.0),
            ("nó · Farol", 700.0, 400.0, 90.0, 30.0),
            ("nó · Orla", 760.0, 410.0, 90.0, 30.0),
            ("nó · Maré", 1160.0, 150.0, 90.0, 30.0),
        ],
    );
    let p = graph_problems(&piled, None);
    assert_eq!(p.len(), 2, "{p:?}");
    // the Explorer without its way back, and a node drawn in full cut by the canvas's edge
    let stuck = shot_of(
        1640,
        930,
        &[
            ("graph-canvas", 356.0, 121.0, 904.0, 799.0),
            ("nó · Farol", 700.0, 400.0, 90.0, 30.0),
            ("nó · Orla", 1220.0, 400.0, 90.0, 30.0),
        ],
    );
    let p = graph_problems(&stuck, Some("Farol"));
    assert_eq!(p.len(), 2, "{p:?}");
    assert!(
        p[0].contains("no way back") && p[1].contains("cut by the edge"),
        "{p:?}"
    );
    assert!(graph_problems(&shot_of(480, 860, &[]), None)[0].contains("not on screen"));
    // a step's number over a node, or far from its edge
    let mut steps = shot_of(
        1640,
        930,
        &[
            ("graph-canvas", 356.0, 121.0, 904.0, 799.0),
            ("nó · Farol", 700.0, 400.0, 90.0, 30.0),
            ("nó · Orla", 900.0, 400.0, 90.0, 30.0),
            ("passo 1", 800.0, 405.0, 60.0, 20.0),
            ("passo 2", 760.0, 420.0, 60.0, 20.0),
        ],
    );
    let p = graph_problems(&steps, None);
    assert!(p.len() == 1 && p[0] == "passo 2 covers nó · Farol", "{p:?}");
    steps.geometry["passo 1"]["longe"] = serde_json::json!(55.0);
    let p = graph_problems(&steps, None);
    assert!(
        p.iter().any(|m| m == "passo 1 is 55 px from its edge"),
        "{p:?}"
    );
}

#[test]
fn the_graph_controls_are_held_to_the_canvas_sides_of_the_design() {
    // the design's canvas: x 357, y 92, 902×827 (the window's border moves its sides by a pixel)
    let shot = || {
        shot_of(
            1640,
            930,
            &[
                ("graph-canvas", 356.0, 91.0, 904.0, 829.0),
                ("zoom", 1214.0, 103.0, 36.0, 97.0),
                ("graph-focus-bar", 368.0, 103.0, 443.0, 36.0),
                ("legenda", 368.0, 788.0, 300.0, 130.0),
                ("minimapa", 1098.0, 812.0, 150.0, 96.0),
            ],
        )
    };
    let p = graph_frame_problems(&shot(), "explorador-largo");
    assert!(p.is_empty(), "{p:?}");
    let mut moved = shot();
    moved.geometry.insert(
        "zoom".to_owned(),
        serde_json::json!({"x": 1200.0, "y": 103.0, "w": 36.0, "h": 99.0}),
    );
    assert_eq!(graph_frame_problems(&moved, "explorador-largo").len(), 1);
    // the filter bar on two lines: the canvas 29 px lower and shorter, its controls still at their sides
    let mut lower = shot();
    for (k, dy) in [
        ("graph-canvas", 29.0),
        ("zoom", 29.0),
        ("graph-focus-bar", 29.0),
    ] {
        let v = lower.geometry.get_mut(k).unwrap();
        v["y"] = serde_json::json!(v["y"].as_f64().unwrap() + dy);
    }
    lower.geometry["graph-canvas"]["h"] = serde_json::json!(800.0);
    let p = graph_frame_problems(&lower, "explorador-largo");
    assert!(p.len() == 1 && p[0].contains("starts at y 120"), "{p:?}");
}

#[test]
fn the_golden_border_moves_edge_anchors_by_one_pixel() {
    let node = Rect {
        x: 10.5,
        y: 877.0,
        w: 44.0,
        h: 40.0,
    };
    let e = expected(node, Edge::Start, Edge::End);
    assert!(close(9.0, e.x) && close(878.0, e.y));
    let e = expected(node, Edge::End, Edge::Start);
    assert!(close(11.5, e.x) && close(876.0, e.y));
    assert!(!close(9.0, 10.5 + 1.0));
}

#[test]
fn every_screen_has_both_goldens_and_every_anchor_is_in_the_wide_frames() {
    for s in screens("asr-x") {
        for golden in [s.wide, s.narrow] {
            assert!(
                golden_dir().join(format!("{golden}.png")).is_file(),
                "{golden}.png"
            );
            let (frame, nodes) = golden_nodes(golden);
            let anchors: &[(&str, &str, Edge, Edge)] = if frame.w >= 700.0 {
                &WIDE_ANCHORS
            } else {
                &NARROW_ANCHORS
            };
            for (_, design, _, _) in anchors {
                assert!(
                    nodes.iter().any(|(n, _)| n == design),
                    "{golden}: “{design}”"
                );
            }
        }
    }
}

#[test]
fn every_graph_state_has_its_golden_and_the_nodes_its_checks_read() {
    let states = graph_states();
    assert_eq!(states.len(), 22);
    for st in states {
        let (frame, nodes) = golden_nodes(&st.golden);
        assert_eq!(
            (frame.w as u32, frame.h as u32),
            (st.width, st.height),
            "{}",
            st.golden
        );
        let twin = dark_twin(&st.golden);
        let (_, design, _) = GRAPH_CANVASES
            .iter()
            .find(|(g, _, _)| *g == twin)
            .unwrap_or_else(|| panic!("{}: no canvas", st.golden));
        for name in std::iter::once(*design)
            .chain(GRAPH_CONTROLS.iter().filter(|c| c.0 == twin).map(|c| c.2))
        {
            assert!(
                nodes.iter().any(|(n, _)| n == name),
                "{}: “{name}”",
                st.golden
            );
        }
    }
}

#[test]
fn the_pixel_limits_file_parses_and_names_only_known_goldens() {
    let l = Limits::load();
    assert_eq!(
        (l.different, l.different_narrow, l.block),
        (0.015, 0.03, 0.08)
    );
    let known: Vec<String> = screens("asr-x")
        .iter()
        .flat_map(|s| [s.wide, s.narrow])
        .chain(["primeiro-uso-largo", "primeiro-uso-estreito-480"])
        .map(str::to_owned)
        .chain(graph_states().into_iter().map(|g| g.golden))
        .collect();
    for g in l.frozen.keys() {
        assert!(known.contains(g), "{g} is not a golden of the test");
    }
    assert_eq!(l.of("not-frozen-largo", 1640), (0.015, 0.08));
    assert_eq!(l.of("not-frozen-estreito-480", 480), (0.03, 0.08));
    let parsed = Limits::parse(
        "[default]\ndifferent = 0.015 # plan\ndifferent_narrow = 0.03\nblock = 0.08\n[frozen]\n\"x\" = [0.1, 0.5]\n",
    )
    .unwrap();
    assert_eq!(parsed.of("x", 1640), (0.1, 0.5));
    assert!(Limits::parse("[default]\ndifferent = 0.015\n").is_err());
}
