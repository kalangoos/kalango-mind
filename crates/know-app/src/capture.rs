//! Development and test aid: draws the window into a PNG and dumps the geometry of the named widgets, then closes.
//! Off unless `KALANGO_MIND_CAPTURA=<file.png>` is set (`KALANGO_MIND_CAPTURA_MS` waits for the data, 1500 by
//! default; `KALANGO_MIND_GEOMETRIA=<file.json>` writes the rectangles). The capture is `WidgetPaintable` →
//! texture → PNG, the "rápida" capture of docs/TELAS.md §8.3.

use gtk::glib;
use gtk::prelude::*;

pub fn schedule(window: &gtk::ApplicationWindow) {
    live_geometry(window);
    let Some(png) = std::env::var_os("KALANGO_MIND_CAPTURA") else {
        return;
    };
    let after = std::env::var("KALANGO_MIND_CAPTURA_MS")
        .ok()
        .and_then(|v| v.parse::<u32>().ok())
        .unwrap_or(1500);
    let win = window.clone();
    glib::timeout_add_local_once(
        std::time::Duration::from_millis(u64::from(after)),
        move || take(&win, std::path::PathBuf::from(png), 40),
    );
}

const EMPTY: &str = "janela sem conteúdo";

/// Captures, writes the geometry and quits. A redraw asked since the last frame (a layout ending, an animation)
/// leaves the window without a drawing until the next frame: then the capture waits for that frame, up to `tries`
/// frames.
fn take(win: &gtk::ApplicationWindow, png: std::path::PathBuf, tries: u32) {
    match capture(win, &png) {
        Err(e) if e == EMPTY && tries > 0 => {
            if let Some(clock) = win.frame_clock() {
                let handler: std::rc::Rc<std::cell::RefCell<Option<glib::SignalHandlerId>>> =
                    std::rc::Rc::default();
                let (w, h) = (win.clone(), handler.clone());
                let id = clock.connect_after_paint(move |c| {
                    if let Some(id) = h.borrow_mut().take() {
                        c.disconnect(id);
                    }
                    let (w, png) = (w.clone(), png.clone());
                    glib::idle_add_local_once(move || take(&w, png, tries - 1));
                });
                *handler.borrow_mut() = Some(id);
                win.queue_draw();
                return;
            }
            eprintln!("kalango-mind-app: captura falhou: {e}");
        }
        Err(e) => eprintln!("kalango-mind-app: captura falhou: {e}"),
        Ok(()) => {}
    }
    if let Some(json) = std::env::var_os("KALANGO_MIND_GEOMETRIA") {
        if let Err(e) = std::fs::write(&json, geometry(win)) {
            eprintln!("kalango-mind-app: geometria falhou: {e}");
        }
    }
    if let Some(app) = win.application() {
        app.quit();
    }
}

/// `KALANGO_MIND_GEOMETRIA_VIVA=<file.json>`: the rectangles of the named widgets, rewritten every 250 ms, so a
/// script that drives the window with `xdotool` knows where to click (test aid, never on in the real app).
fn live_geometry(window: &gtk::ApplicationWindow) {
    let Some(json) = std::env::var_os("KALANGO_MIND_GEOMETRIA_VIVA") else {
        return;
    };
    let win = window.clone();
    glib::timeout_add_local(std::time::Duration::from_millis(250), move || {
        let tmp = std::path::Path::new(&json).with_extension("tmp");
        if std::fs::write(&tmp, geometry(&win)).is_ok() {
            let _ = std::fs::rename(&tmp, &json);
        }
        glib::ControlFlow::Continue
    });
}

fn capture(win: &gtk::ApplicationWindow, path: &std::path::Path) -> Result<(), String> {
    let (w, h) = (win.width(), win.height());
    let paintable = gtk::WidgetPaintable::new(Some(win));
    let snapshot = gtk::Snapshot::new();
    paintable.snapshot(&snapshot, f64::from(w), f64::from(h));
    let node = snapshot.to_node().ok_or(EMPTY)?;
    let renderer = win
        .native()
        .and_then(|n| n.renderer())
        .ok_or("sem renderizador")?;
    let texture = renderer.render_texture(&node, None);
    texture
        .save_to_png(path)
        .map_err(|e| format!("{}: {e}", path.display()))
}

/// `{"nome": {"x":..,"y":..,"w":..,"h":..}}` for every widget that has a name, relative to the window.
fn geometry(win: &gtk::ApplicationWindow) -> String {
    let mut out = serde_json::Map::new();
    fn walk(
        w: &gtk::Widget,
        root: &gtk::Widget,
        out: &mut serde_json::Map<String, serde_json::Value>,
    ) {
        let name = w.widget_name();
        if let (Some(c), true) = (w.downcast_ref::<crate::ui::graph::Canvas>(), w.is_mapped()) {
            // the graph's nodes are drawn, not widgets: their rectangles come from the canvas (every one that
            // shows, even in part), in the canvas's own coordinates: from its content's corner, inside its border;
            // two nodes of the same name are "nó · X" and "nó · X #2"
            if let Some(o) = w.compute_point(root, &gtk::graphene::Point::new(0.0, 0.0)) {
                let (cw, ch) = (f64::from(w.width()), f64::from(w.height()));
                for (n, r) in c.node_rects() {
                    if r.x + r.w <= 0.0 || r.y + r.h <= 0.0 || r.x >= cw || r.y >= ch {
                        continue;
                    }
                    let mut key = n.clone();
                    let mut k = 1;
                    while out.contains_key(&key) {
                        k += 1;
                        key = format!("{n} #{k}");
                    }
                    out.insert(
                        key,
                        serde_json::json!({"x": f64::from(o.x()) + r.x, "y": f64::from(o.y()) + r.y,
                            "w": r.w, "h": r.h}),
                    );
                }
                // the "Why" steps' words, and how far each sits from its edge
                for (n, r, gap) in c.step_rects() {
                    out.entry(n).or_insert_with(|| {
                        serde_json::json!({"x": f64::from(o.x()) + r.x, "y": f64::from(o.y()) + r.y,
                            "w": r.w, "h": r.h, "longe": gap})
                    });
                }
                // where a word set beside its edge is tied to it (the dot)
                for (n, (x, y)) in c.step_dots() {
                    out.entry(n).or_insert_with(|| {
                        serde_json::json!({"x": f64::from(o.x()) + x, "y": f64::from(o.y()) + y, "w": 0.0, "h": 0.0})
                    });
                }
            }
        }
        if !name.is_empty() && w.is_mapped() && !name.starts_with("Gtk") {
            if let Some(r) = w.compute_bounds(root) {
                #[cfg_attr(not(any(test, feature = "test-hooks")), allow(unused_mut))]
                let mut rect =
                    serde_json::json!({"x": r.x(), "y": r.y(), "w": r.width(), "h": r.height()});
                // in a test build only (the words on screen are the person's knowledge, and the released binary
                // writes this file wherever its variable says): a named label also says what it shows (a toast's
                // words), a named toggle whether it is on (the export's format), for the display tests
                #[cfg(any(test, feature = "test-hooks"))]
                {
                    if let Some(l) = w.downcast_ref::<gtk::Label>() {
                        rect["text"] = l.text().to_string().into();
                    }
                    if let Some(t) = w.downcast_ref::<gtk::ToggleButton>() {
                        rect["active"] = t.is_active().into();
                    }
                }
                out.insert(name.to_string(), rect);
            }
        }
        let mut c = w.first_child();
        while let Some(ch) = c {
            walk(&ch, root, out);
            c = ch.next_sibling();
        }
    }
    let root: gtk::Widget = win.clone().upcast();
    walk(&root, &root, &mut out);
    // the other windows on the screen (a dialog the app opened), by their titles; in a test build only
    #[cfg(any(test, feature = "test-hooks"))]
    let others: Vec<String> = gtk::Window::list_toplevels()
        .into_iter()
        .filter_map(|w| w.downcast::<gtk::Window>().ok())
        .filter(|w| {
            w.is_visible() && w.upcast_ref::<gtk::Widget>() != win.upcast_ref::<gtk::Widget>()
        })
        .map(|w| w.title().map(|t| t.to_string()).unwrap_or_default())
        .collect();
    #[cfg(any(test, feature = "test-hooks"))]
    out.insert("windows".into(), others.into());
    serde_json::to_string_pretty(&out).unwrap_or_default()
}

/// The mapped, sensitive button of that name in the window (the display tests click it; a test build only).
#[cfg(any(test, feature = "test-hooks"))]
pub fn named_button(win: &gtk::ApplicationWindow, name: &str) -> Option<gtk::Button> {
    fn find(w: &gtk::Widget, name: &str) -> Option<gtk::Button> {
        if w.widget_name() == name && w.is_mapped() && w.is_sensitive() {
            if let Some(b) = w.downcast_ref::<gtk::Button>() {
                return Some(b.clone());
            }
        }
        let mut c = w.first_child();
        while let Some(ch) = c {
            if let Some(b) = find(&ch, name) {
                return Some(b);
            }
            c = ch.next_sibling();
        }
        None
    }
    find(win.upcast_ref(), name)
}
