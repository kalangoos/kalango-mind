//! Kalango Mind's window: a thin client of the `kalango-knowd` service (it never opens the database; closing the
//! window stops nothing). See docs/TELAS.md.
//!
//! `kalango-mind-app [--section explorer|review|timeline|why|vault|context|permissions|quarantine|forget|settings]
//! [--fact <asr-…>] [--search <text>]` (`--fact` opens that fact: its detail in the Explorer, or the timeline / why
//! pages; `--search` types the text in the header field, so the Explorer opens with its results).
//! For development and the screenshots: `KALANGO_MIND_TAMANHO=1400x790` (window size), `KALANGO_MIND_TEMA=claro|escuro`,
//! `KALANGO_MIND_KNOWD` (the `kalango-knowd` to start), `KALANGO_MIND_SONDA_S` (probe period),
//! `KALANGO_MIND_CAPTURA=<png>` (draw the window to a file and quit), `KALANGO_MIND_DEBUG_WIDTH=1`.
//! The service socket is `$XDG_RUNTIME_DIR/kalango/know.sock`; tests point `XDG_RUNTIME_DIR` at a private folder.

mod api;
mod capture;
mod confirm;
mod daemon;
mod dates;
mod explore;
mod fact_view;
mod first_use;
mod forget;
mod graph_model;
mod i18n;
#[rustfmt::skip]
mod icon_data;
mod motion;
mod queue;
mod service;
mod settings_view;
mod shells_view;
mod style;
mod ui;
mod vault_view;
mod vm;
mod worker;

#[cfg(test)]
mod call_tests;
#[cfg(test)]
mod display_tests;
#[cfg(test)]
mod i18n_tests;
mod pixel;
#[cfg(test)]
mod service_b_tests;
#[cfg(test)]
mod service_tests;

use gtk::prelude::*;

/// What a test build (`--features test-hooks`) says when it starts, and what the display tests look for in the binary.
#[cfg(any(test, feature = "test-hooks"))]
const TEST_BUILD_MARK: &str = "kalango-mind-app: a test build, with the display tests' hooks";

/// What one call of the app asks for (its arguments).
#[derive(Debug, PartialEq)]
enum Call {
    /// Open the window (or, open already, bring it forward) on a section, a fact, a search.
    Open {
        section: Option<ui::Section>,
        fact: Option<String>,
        search: Option<String>,
    },
    Help,
    /// `--comparar <capture> <golden> <map> [x,y,w,h ...]` (a tool of the screenshots; no window)
    Compare(String, String, String, Vec<(usize, usize, usize, usize)>),
}

/// The arguments of a call (without the program's name), or what is wrong with them.
fn parse_call(args: &[String]) -> Result<Call, String> {
    let mut args = args.iter().cloned();
    let (mut section, mut fact, mut search) = (None, None, None);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--section" => {
                let Some(s) = args.next().and_then(|k| ui::Section::from_key(&k)) else {
                    return Err("--section pede um de: explorer review timeline why vault context permissions quarantine forget settings".into());
                };
                section = Some(s);
            }
            "--fact" => {
                let Some(f) = args.next().filter(|f| !f.is_empty() && f.len() <= 200) else {
                    return Err("--fact pede o id de um fato (asr-…)".into());
                };
                fact = Some(f);
            }
            "--search" => {
                let Some(q) = args
                    .next()
                    .filter(|q| !q.trim().is_empty() && q.len() <= 2_000)
                else {
                    return Err("--search pede o texto a buscar".into());
                };
                search = Some(q);
            }
            "--comparar" => {
                let (Some(c), Some(g), Some(m)) = (args.next(), args.next(), args.next()) else {
                    return Err(
                        "--comparar <captura.png> <ouro.png> <mapa.png> [x,y,w,h ...]".into(),
                    );
                };
                // the rest are rectangles of the golden to ignore (no data in the app for them)
                let masks = args
                    .by_ref()
                    .filter_map(|r| {
                        let v: Vec<usize> = r.split(',').filter_map(|n| n.parse().ok()).collect();
                        (v.len() == 4).then(|| (v[0], v[1], v[2], v[3]))
                    })
                    .collect();
                return Ok(Call::Compare(c, g, m, masks));
            }
            "--help" | "-h" => return Ok(Call::Help),
            other => return Err(format!("argumento desconhecido: {other}")),
        }
    }
    Ok(Call::Open {
        section,
        fact,
        search,
    })
}

fn main() -> gtk::glib::ExitCode {
    #[cfg(feature = "test-hooks")]
    eprintln!("{TEST_BUILD_MARK}");
    let argv: Vec<String> = std::env::args().collect();
    // (checked here, in the call itself: a wrong argument is said where it was typed, and only a good call goes on to
    // the window — the open one, when there is one)
    match parse_call(&argv[1..]) {
        Err(e) => {
            eprintln!("kalango-mind-app: {e}");
            return gtk::glib::ExitCode::FAILURE;
        }
        Ok(Call::Help) => {
            println!("kalango-mind-app [--section <seção>] [--fact <asr-…>] [--search <texto>]");
            return gtk::glib::ExitCode::SUCCESS;
        }
        Ok(Call::Compare(c, g, m, masks)) => {
            return match pixel::cli(c.as_ref(), g.as_ref(), m.as_ref(), &masks) {
                Ok(()) => gtk::glib::ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("kalango-mind-app: {e}");
                    gtk::glib::ExitCode::FAILURE
                }
            };
        }
        Ok(Call::Open { .. }) => {}
    }
    // one window per person: a second call brings it forward, on the section, fact or search it asks for — the app
    // handles the command line, which the second call hands to the first (docs/TELAS.md §5.4)
    // `KALANGO_MIND_NON_UNIQUE=1` only for the captures and tests, which open several windows side by side
    let mut flags = gtk::gio::ApplicationFlags::HANDLES_COMMAND_LINE;
    if std::env::var_os("KALANGO_MIND_NON_UNIQUE").is_some() {
        flags |= gtk::gio::ApplicationFlags::NON_UNIQUE;
    }
    let app = gtk::Application::builder()
        .application_id("os.kalango.Mind")
        .flags(flags)
        .build();
    app.connect_command_line(|app, line| {
        let args: Vec<String> = line
            .arguments()
            .iter()
            .skip(1)
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        match parse_call(&args) {
            Ok(Call::Open {
                section,
                fact,
                search,
            }) => {
                open(app, section, fact, search);
                0
            }
            // (the call checked its arguments before handing them over: only another program's call gets here)
            _ => 1,
        }
    });
    // (started by the system without a command line: D-Bus activation, a launcher's "Activate")
    app.connect_activate(|app| open(app, None, None, None));
    // (GApplication reads only its own options from these; ours go to the command-line handler)
    app.run_with_args(&argv)
}

/// The window on `section`, `fact` and `search`: built the first time, brought forward (and moved there) after.
fn open(
    app: &gtk::Application,
    section: Option<ui::Section>,
    fact: Option<String>,
    search: Option<String>,
) {
    if let Some(w) = app.active_window() {
        ui::open_at(section, fact);
        if let (Some(q), Ok(w)) = (&search, w.clone().downcast::<gtk::ApplicationWindow>()) {
            type_search(&w, q);
        }
        w.present();
        return;
    }
    let win = ui::build(app, section, fact);
    if let Some(q) = &search {
        type_search(&win, q);
    }
    capture::schedule(&win);
}

/// Types `text` in the header's search field, as a person would: the field's own handler searches and opens the
/// Explorer.
fn type_search(win: &gtk::ApplicationWindow, text: &str) {
    fn find(w: &gtk::Widget, name: &str) -> Option<gtk::Widget> {
        if w.widget_name() == name {
            return Some(w.clone());
        }
        let mut c = w.first_child();
        while let Some(ch) = c {
            if let Some(found) = find(&ch, name) {
                return Some(found);
            }
            c = ch.next_sibling();
        }
        None
    }
    match find(win.upcast_ref(), "search-entry").and_then(|w| w.downcast::<gtk::Entry>().ok()) {
        Some(entry) => entry.set_text(text),
        None => eprintln!("kalango-mind-app: --search: o campo de busca não existe nesta janela"),
    }
}
