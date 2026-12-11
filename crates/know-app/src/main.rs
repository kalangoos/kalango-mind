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

fn main() -> gtk::glib::ExitCode {
    #[cfg(feature = "test-hooks")]
    eprintln!("{TEST_BUILD_MARK}");
    let mut args = std::env::args().skip(1);
    let mut section: Option<ui::Section> = None;
    let mut fact: Option<String> = None;
    let mut search: Option<String> = None;
    while let Some(a) = args.next() {
        match a.as_str() {
            "--section" => {
                let Some(s) = args.next().and_then(|k| ui::Section::from_key(&k)) else {
                    eprintln!("kalango-mind-app: --section pede um de: explorer review timeline why vault context permissions quarantine forget settings");
                    return gtk::glib::ExitCode::FAILURE;
                };
                section = Some(s);
            }
            "--fact" => {
                let Some(f) = args.next().filter(|f| !f.is_empty() && f.len() <= 200) else {
                    eprintln!("kalango-mind-app: --fact pede o id de um fato (asr-…)");
                    return gtk::glib::ExitCode::FAILURE;
                };
                fact = Some(f);
            }
            "--search" => {
                let Some(q) = args
                    .next()
                    .filter(|q| !q.trim().is_empty() && q.len() <= 2_000)
                else {
                    eprintln!("kalango-mind-app: --search pede o texto a buscar");
                    return gtk::glib::ExitCode::FAILURE;
                };
                search = Some(q);
            }
            "--comparar" => {
                let (Some(c), Some(g), Some(m)) = (args.next(), args.next(), args.next()) else {
                    eprintln!("kalango-mind-app: --comparar <captura.png> <ouro.png> <mapa.png> [x,y,w,h ...]");
                    return gtk::glib::ExitCode::FAILURE;
                };
                // the rest are rectangles of the golden to ignore (no data in the app for them)
                let masks: Vec<(usize, usize, usize, usize)> = args
                    .by_ref()
                    .filter_map(|r| {
                        let v: Vec<usize> = r.split(',').filter_map(|n| n.parse().ok()).collect();
                        (v.len() == 4).then(|| (v[0], v[1], v[2], v[3]))
                    })
                    .collect();
                return match pixel::cli(c.as_ref(), g.as_ref(), m.as_ref(), &masks) {
                    Ok(()) => gtk::glib::ExitCode::SUCCESS,
                    Err(e) => {
                        eprintln!("kalango-mind-app: {e}");
                        gtk::glib::ExitCode::FAILURE
                    }
                };
            }
            "--help" | "-h" => {
                println!(
                    "kalango-mind-app [--section <seção>] [--fact <asr-…>] [--search <texto>]"
                );
                return gtk::glib::ExitCode::SUCCESS;
            }
            other => {
                eprintln!("kalango-mind-app: argumento desconhecido: {other}");
                return gtk::glib::ExitCode::FAILURE;
            }
        }
    }
    // one window per person: a second call only brings it forward (docs/TELAS.md §5.4)
    // `KALANGO_MIND_NON_UNIQUE=1` only for the captures and tests, which open several windows side by side
    let flags = if std::env::var_os("KALANGO_MIND_NON_UNIQUE").is_some() {
        gtk::gio::ApplicationFlags::NON_UNIQUE
    } else {
        gtk::gio::ApplicationFlags::default()
    };
    let app = gtk::Application::builder()
        .application_id("os.kalango.Mind")
        .flags(flags)
        .build();
    app.connect_activate(move |app| {
        if let Some(w) = app.active_window() {
            w.present();
            return;
        }
        let win = ui::build(app, section, fact.clone());
        if let Some(q) = &search {
            type_search(&win, q);
        }
        capture::schedule(&win);
    });
    app.run_with_args::<&str>(&[])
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
