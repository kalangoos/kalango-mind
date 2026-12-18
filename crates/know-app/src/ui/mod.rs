//! The window: the 64 px rail with the app icon and the sections, the 48 px toolbar (breadcrumb, "Buscar no
//! conhecimento ou pedir…" and the window controls drawn as the sibling Kalango apps do), the pages, and the
//! adaptive layout: **wide** (rail + breadcrumb + search) from 700 px, **narrow** below (no rail, a page selector in
//! the toolbar). No fixed window size: the layout follows the width the window gets.
//!
//! Structure and measures follow the Design System page "39 · Kalango Mind" (see `testes/design/*.json`); the shell
//! is the pattern of `kalango-train-app/src/ui/mod.rs`.

pub mod anim;
pub mod approve;
pub mod browse;
pub mod clamp;
pub mod detail;
pub mod explorer;
pub mod extra;
pub mod fact;
pub mod first_use;
pub mod forget;
pub mod graph;
pub mod kit;
pub mod parts;
pub mod quarantine;
pub mod review;
pub mod settings;
pub mod shells;
pub mod vault;
pub mod widgets;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::glib;
use gtk::prelude::*;

use crate::i18n::tr;
use crate::vm::{self, EngineState, Probe, StartAttempt, Tone};
use crate::worker::{Req, Resp, Worker};
use anim::Anims;
use widgets::{button, hbox, icon, label, vbox, Kind};

/// A callback the shell hands to the pages (toast, go to a section, open first use).
type Callback<A> = Rc<dyn Fn(A)>;
type ToastFn = Rc<dyn Fn(&str, Tone)>;

/// The search field's width in the wide toolbar when there is room (the design's 380 px).
const SEARCH_WIDTH: i32 = 380;

/// The name of the first-use page in the stack (it is not a destination of the rail).
const FIRST_USE_PAGE: &str = "first-use";

/// Width classes: wide (rail, breadcrumb, search) and narrow (page selector, one column).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    Wide,
    Narrow,
}

impl Layout {
    pub fn of(width: i32) -> Layout {
        if width >= 700 {
            Layout::Wide
        } else {
            Layout::Narrow
        }
    }
}

/// The destinations of the rail, in the design's order (Ajustes at the foot).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    Explorer,
    Review,
    Timeline,
    Vault,
    Context,
    Permissions,
    Quarantine,
    Forget,
    Settings,
    /// "Por que você acredita nisso?": not a destination of the rail (the Explorer's inspector and the shells lead to it).
    Why,
}

impl Section {
    pub const RAIL: [Section; 8] = [
        Section::Explorer,
        Section::Review,
        Section::Timeline,
        Section::Vault,
        Section::Context,
        Section::Permissions,
        Section::Quarantine,
        Section::Forget,
    ];
    pub fn title(self) -> &'static str {
        match self {
            Section::Explorer => tr("Explorer"),
            Section::Review => tr("Review"),
            Section::Timeline => tr("Timeline"),
            Section::Vault => tr("Vault"),
            Section::Context => tr("Context"),
            Section::Permissions => tr("Permissions"),
            Section::Quarantine => tr("Quarantine"),
            Section::Forget => tr("Forget and export"),
            Section::Settings => tr("Settings"),
            Section::Why => tr("Why do you believe this?"),
        }
    }
    fn icon(self) -> &'static str {
        match self {
            Section::Explorer => "graph",
            Section::Review => "check",
            Section::Timeline => "clock",
            Section::Vault => "folder",
            Section::Context => "eye",
            Section::Permissions => "shield",
            Section::Quarantine => "alert",
            Section::Forget => "trash",
            Section::Settings => "gear",
            Section::Why => "graph",
        }
    }
    pub fn key(self) -> &'static str {
        match self {
            Section::Explorer => "explorer",
            Section::Review => "review",
            Section::Timeline => "timeline",
            Section::Vault => "vault",
            Section::Context => "context",
            Section::Permissions => "permissions",
            Section::Quarantine => "quarantine",
            Section::Forget => "forget",
            Section::Settings => "settings",
            Section::Why => "why",
        }
    }
    /// From the `--section` argument.
    pub fn from_key(k: &str) -> Option<Section> {
        Self::RAIL
            .iter()
            .copied()
            .chain([Section::Settings, Section::Why])
            .find(|s| s.key() == k)
    }
}

/// What every page shares: the worker, the animations and the engine state.
pub struct Ctx {
    pub window: gtk::ApplicationWindow,
    pub worker: Worker,
    pub anims: Anims,
    pub layout: Cell<Layout>,
    pub state: RefCell<EngineState>,
    pub probe: RefCell<Option<Probe>>,
    generation: Cell<u64>,
    toast: RefCell<Option<ToastFn>>,
    first_use: RefCell<Option<Rc<dyn Fn()>>>,
    go: RefCell<Option<Callback<Section>>>,
    /// (target, the name to show for it)
    forget_to: RefCell<Option<Callback<(String, String)>>>,
    detail_to: RefCell<Option<Callback<String>>>,
    /// The assertion the Timeline and "Why" pages show (set by whoever leads there).
    pub fact: RefCell<Option<String>>,
    /// The report of the import the first use ran, for the vault page to show as its last reading.
    pub imported: RefCell<Option<crate::service::SyncReport>>,
    /// The tab and, maybe, the item the review queue opens on when it shows next (the vault's conflicts lead there).
    pub review: RefCell<Option<(crate::queue::Tab, Option<String>)>>,
    /// Worker answers for controls that are not pages (`extra::submit` with their own key).
    handlers: RefCell<Vec<(&'static str, AnswerFn)>>,
}

/// A handler of worker answers (see [`Ctx::on_answer`]).
pub type AnswerFn = Rc<dyn Fn(u64, Box<dyn std::any::Any + Send>)>;

impl Ctx {
    /// Opens the Timeline or the "Why" page on one assertion.
    pub fn open_fact(&self, s: Section, assertion: &str) {
        *self.fact.borrow_mut() = Some(assertion.to_owned());
        self.go(s);
    }
    /// Opens the review queue on a tab and, when given, one of its items.
    pub fn open_review(&self, tab: crate::queue::Tab, item: Option<&str>) {
        *self.review.borrow_mut() = Some((tab, item.map(str::to_owned)));
        self.go(Section::Review);
    }
    /// Opens a node in the Explorer's detail page.
    pub fn open_detail(&self, target: &str) {
        let f = self.detail_to.borrow().clone();
        if let Some(f) = f {
            f(target.to_owned());
        }
    }
    /// Routes the worker answers sent with `key` to `f` (a control that lives outside the pages of `extra`).
    pub fn on_answer(&self, key: &'static str, f: AnswerFn) {
        let mut h = self.handlers.borrow_mut();
        h.retain(|(k, _)| *k != key);
        h.push((key, f));
    }
    pub fn toast(&self, text: &str, tone: Tone) {
        let f = self.toast.borrow().clone();
        if let Some(f) = f {
            f(text, tone);
        }
    }
    /// Shows a section's page.
    pub fn go(&self, s: Section) {
        let f = self.go.borrow().clone();
        if let Some(f) = f {
            f(s);
        }
    }
    /// Hands a target to "Esquecer e exportar" with the name the person knows it by (the preview is asked there;
    /// nothing is removed from here). The forget screen shows the name, never the service's id.
    pub fn forget_target(&self, target: &str, name: &str) {
        let f = self.forget_to.borrow().clone();
        if let Some(f) = f {
            f((target.to_owned(), name.to_owned()));
        }
    }
    /// Opens the first-use page ("Primeiro uso").
    pub fn go_first_use(&self) {
        let f = self.first_use.borrow().clone();
        if let Some(f) = f {
            f();
        }
    }
    /// Asks for a fresh probe; only the newest answer is applied.
    pub fn refresh(&self) {
        let g = self.generation.get() + 1;
        self.generation.set(g);
        self.worker.send(Req::Probe { generation: g });
    }
}

struct Shell {
    ctx: Rc<Ctx>,
    rail: gtk::WindowHandle,
    nav_buttons: Vec<(Section, gtk::Button, gtk::Box)>,
    stack: gtk::Stack,
    small_icon: gtk::Image,
    crumb: gtk::Label,
    search: gtk::Box,
    entry: gtk::Entry,
    /// The search field's holder, the widget that moves between the toolbar and the narrow search row.
    search_holder: gtk::Box,
    toolbar: gtk::Box,
    toolbar_gap: gtk::Box,
    search_row: gtk::Box,
    page_button: gtk::MenuButton,
    page_label: gtk::Label,
    menu_button: gtk::MenuButton,
    section: Cell<Section>,
    explorer: Rc<explorer::Explorer>,
    first_use: Rc<first_use::FirstUse>,
    forget: Rc<forget::Forget>,
    extra: Vec<(Section, &'static str, Rc<dyn extra::Page>)>,
    banner: EngineBannerUi,
    /// Where the last "Ligar o motor" stands (the banner says it until the engine answers).
    start: RefCell<StartAttempt>,
    /// A "Ver o registro" is being read (up to two `journalctl` runs): another click meanwhile is not queued.
    log_pending: Cell<bool>,
    toast_box: gtk::Box,
    toast_label: gtk::Label,
    toast_serial: Cell<u64>,
    /// The window's overlay: the toast is placed in its coordinates.
    over: gtk::Overlay,
}

/// The engine banner above every page (docs/TELAS.md §5.2): icon, words, "Ligar o motor" and "Ver o registro"
/// beside them when wide, under them when narrow.
struct EngineBannerUi {
    root: gtk::Box,
    top: gtk::Box,
    icon: gtk::Box,
    title: gtk::Label,
    text: gtk::Label,
    failure: gtk::Label,
    actions: gtk::Box,
    start: gtk::Button,
    log: gtk::Button,
}

impl EngineBannerUi {
    fn new() -> EngineBannerUi {
        let root = vbox(10);
        root.add_css_class("banner");
        root.set_widget_name("banner");
        root.set_visible(false);
        let top = hbox(12);
        let ic = hbox(0);
        ic.add_css_class("banner-icon");
        ic.set_valign(gtk::Align::Center);
        ic.set_widget_name("banner-icon");
        top.append(&ic);
        let col = vbox(2);
        col.set_hexpand(true);
        col.set_valign(gtk::Align::Center);
        // the design's line heights (16 and 15 px): the banner is as tall as its buttons when wide
        let title = label("", &["banner-title"]);
        widgets::line_height(&title, 16);
        let text = widgets::wrapping("", &["banner-text"]);
        widgets::line_height(&text, 15);
        let failure = widgets::wrapping("", &["banner-text", "error-fg"]);
        failure.set_widget_name("banner-failure");
        widgets::line_height(&failure, 15);
        failure.set_visible(false);
        col.append(&title);
        col.append(&text);
        col.append(&failure);
        top.append(&col);
        let actions = hbox(8);
        actions.set_valign(gtk::Align::Center);
        actions.set_halign(gtk::Align::Start);
        let start = button(tr("Start the engine"), Kind::Primary);
        start.set_widget_name("btn-start");
        let log = button(tr("See the log"), Kind::Flat);
        log.set_widget_name("btn-log");
        actions.append(&start);
        actions.append(&log);
        top.append(&actions);
        root.append(&top);
        EngineBannerUi {
            root,
            top,
            icon: ic,
            title,
            text,
            failure,
            actions,
            start,
            log,
        }
    }

    /// Shows what the engine state and the last start ask for (nothing at all when the engine is not off).
    fn show(&self, state: &EngineState, start: &StartAttempt) {
        let Some(b) = vm::engine_banner(state, start) else {
            self.root.set_visible(false);
            return;
        };
        for c in ["ok", "warn", "error", "info", "accent"] {
            self.root.remove_css_class(c);
        }
        self.root.add_css_class(b.tone.class());
        widgets::clear(&self.icon);
        self.icon
            .append(&icon(b.icon, 32, &[&format!("{}-fg", b.tone.class())]));
        self.title.set_text(&b.title);
        self.text.set_text(&b.text);
        self.failure
            .set_text(b.failure.as_deref().unwrap_or_default());
        self.failure.set_visible(b.failure.is_some());
        self.start.set_label(&b.start_label);
        self.start.set_sensitive(b.can_start);
        self.root.set_visible(true);
    }

    /// Wide: the actions beside the words. Narrow: under them, aligned with the icon (the design's 480 px banner).
    fn set_layout(&self, l: Layout) {
        let in_top = self.actions.parent().as_ref() == Some(self.top.upcast_ref());
        if l == Layout::Narrow && in_top {
            self.top.remove(&self.actions);
            self.root.append(&self.actions);
        } else if l == Layout::Wide && !in_top {
            self.root.remove(&self.actions);
            self.top.append(&self.actions);
        }
    }
}

/// The app icon (the lilac graph of the system's icon family).
pub fn app_icon(px: i32) -> gtk::Image {
    let bytes = glib::Bytes::from_static(include_bytes!("../../assets/icone-kalango-mind.png"));
    let img = match gtk::gdk::Texture::from_bytes(&bytes) {
        Ok(t) => gtk::Image::from_paintable(Some(&t)),
        Err(_) => gtk::Image::new(),
    };
    img.set_pixel_size(px);
    img
}

/// `(width, height)` of the first window: `$KALANGO_MIND_TAMANHO` (`1640x930`) or 1280 × 800.
pub fn initial_size() -> (i32, i32) {
    std::env::var("KALANGO_MIND_TAMANHO")
        .ok()
        .and_then(|s| {
            let (a, b) = s.split_once('x')?;
            Some((a.parse().ok()?, b.parse().ok()?))
        })
        .unwrap_or((1280, 800))
}

fn probe_interval() -> u32 {
    std::env::var("KALANGO_MIND_SONDA_S")
        .ok()
        .and_then(|v| v.parse().ok())
        .filter(|s| (1..=3600).contains(s))
        .unwrap_or(5)
}

/// The open window's way to a section and a fact ([`open_at`]).
type OpenAt = Rc<dyn Fn(Option<Section>, Option<String>)>;

thread_local! {
    static OPEN_AT: RefCell<Option<OpenAt>> = const { RefCell::new(None) };
}

/// Shows `section` (and `fact`) in the window [`build`] made, as `--section` / `--fact` do when it opens: for a call of
/// the app while its window is already open. False without a window.
pub fn open_at(section: Option<Section>, fact: Option<String>) -> bool {
    let f = OPEN_AT.with(|o| o.borrow().clone());
    match f {
        Some(f) => {
            f(section, fact);
            true
        }
        None => false,
    }
}

pub fn build(
    app: &gtk::Application,
    start: Option<Section>,
    fact: Option<String>,
) -> gtk::ApplicationWindow {
    let display = gtk::gdk::Display::default().expect("display");
    // pixel comparisons (docs/TELAS.md 8.3): text laid out without hinting, as the design tool draws it
    if std::env::var_os("KALANGO_MIND_SEM_HINTING").is_some() {
        if let Some(settings) = gtk::Settings::default() {
            // and no animations: a capture must never catch a fade half way
            settings.set_gtk_enable_animations(false);
            settings.set_gtk_hint_font_metrics(false);
            settings.set_gtk_xft_hinting(1);
            settings.set_gtk_xft_hintstyle(Some("hintnone"));
            settings.set_gtk_xft_antialias(1);
            settings.set_gtk_xft_rgba(Some("none"));
        }
    }
    let provider = gtk::CssProvider::new();
    provider.load_from_string(&format!(
        "{}\nflowboxchild {{ padding: 0; }}",
        crate::style::css(crate::style::wants_light())
    ));
    // above the user's gtk.css so a desktop theme cannot round the buttons or strip their padding
    gtk::style_context_add_provider_for_display(
        &display,
        &provider,
        gtk::STYLE_PROVIDER_PRIORITY_USER + 1,
    );

    let (w, h) = initial_size();
    let window = gtk::ApplicationWindow::builder()
        .application(app)
        .title(tr("Kalango Mind"))
        .default_width(w)
        .default_height(h)
        .build();
    window.add_css_class("mind");
    // the client-side frame keeps invisible resize edges inside the size GTK is asked for, so the drawn window comes
    // out a few pixels smaller than the design's (1640 x 930): once mapped, ask for the edges on top
    {
        let done = Cell::new(false);
        window.connect_map(move |win| {
            if done.replace(true) {
                return;
            }
            let win = win.clone();
            glib::idle_add_local_once(move || {
                let (rw, rh) = win.default_size();
                let (dw, dh) = (rw - win.width(), rh - win.height());
                if win.width() > 0
                    && (dw > 0 || dh > 0)
                    && !win.is_maximized()
                    && !win.is_fullscreen()
                {
                    win.set_default_size(rw + dw, rh + dh);
                }
            });
        });
    }
    window.set_icon_name(Some("kalango-mind"));
    // a titlebar of nothing: the window keeps the client-side frame (resize edges) and draws its own toolbar
    let no_titlebar = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    no_titlebar.set_visible(false);
    window.set_titlebar(Some(&no_titlebar));

    let (worker, answers) = Worker::start();
    let anims = Anims::new(&window);
    let ctx = Rc::new(Ctx {
        window: window.clone(),
        worker,
        anims,
        layout: Cell::new(Layout::of(w)),
        state: RefCell::new(EngineState::Starting),
        probe: RefCell::new(None),
        generation: Cell::new(0),
        toast: RefCell::new(None),
        first_use: RefCell::new(None),
        go: RefCell::new(None),
        forget_to: RefCell::new(None),
        detail_to: RefCell::new(None),
        fact: RefCell::new(None),
        imported: RefCell::new(None),
        review: RefCell::new(None),
        handlers: RefCell::new(Vec::new()),
    });

    // rail (64 px: icon, divider, the 8 destinations, a gap, Ajustes)
    let rail = vbox(4);
    rail.add_css_class("rail");
    rail.set_size_request(64, -1);
    rail.set_hexpand(false);
    let big_icon = app_icon(36);
    big_icon.set_halign(gtk::Align::Center);
    rail.append(&big_icon);
    let div = hbox(0);
    div.add_css_class("divider");
    div.set_halign(gtk::Align::Center);
    rail.append(&div);
    let mut nav_buttons = Vec::new();
    let mk_nav = |s: Section| {
        let b = gtk::Button::new();
        b.add_css_class("nav");
        b.set_widget_name(&format!("nav-{}", s.key()));
        b.set_tooltip_text(Some(s.title()));
        b.set_halign(gtk::Align::Center);
        let ov = gtk::Overlay::new();
        let ic = icon(s.icon(), 24, &[]);
        ic.set_size_request(44, 40);
        ov.set_child(Some(&ic));
        let marker = hbox(0);
        marker.add_css_class("nav-marker");
        marker.set_halign(gtk::Align::Start);
        marker.set_valign(gtk::Align::Center);
        marker.set_visible(false);
        ov.add_overlay(&marker);
        b.set_child(Some(&ov));
        b.update_property(&[gtk::accessible::Property::Label(s.title())]);
        (s, b, marker)
    };
    for s in Section::RAIL {
        let t = mk_nav(s);
        rail.append(&t.1);
        nav_buttons.push(t);
    }
    let gap = vbox(0);
    gap.set_vexpand(true);
    rail.append(&gap);
    let t = mk_nav(Section::Settings);
    rail.append(&t.1);
    nav_buttons.push(t);
    let rail_handle = gtk::WindowHandle::new();
    rail_handle.set_child(Some(&rail));

    // toolbar (48 px)
    let toolbar = hbox(10);
    toolbar.add_css_class("toolbar");
    toolbar.set_widget_name("toolbar");
    let small_icon = app_icon(24);
    toolbar.append(&small_icon);
    let brand = label(tr("Kalango Mind"), &["app-title"]);
    brand.set_widget_name("brand");
    toolbar.append(&brand);
    // the breadcrumb is the first to give way when the toolbar is short of room
    let crumb = label("", &["muted", "t13"]);
    crumb.set_ellipsize(gtk::pango::EllipsizeMode::End);
    toolbar.append(&crumb);
    let toolbar_gap = widgets::spacer();
    toolbar.append(&toolbar_gap);
    let search = hbox(8);
    search.add_css_class("searchbox");
    search.set_widget_name("search");
    let search_row = hbox(0);
    search_row.set_widget_name("search-row");
    search_row.set_margin_start(10);
    search_row.set_margin_end(10);
    search_row.set_margin_bottom(10);
    search_row.set_visible(false);
    search.set_size_request(-1, 32);
    search.set_hexpand(false);
    search.set_valign(gtk::Align::Center);
    search.append(&icon("spark", 13, &["accent-fg"]));
    let entry = gtk::Entry::new();
    entry.set_placeholder_text(Some(tr("Search knowledge or ask…")));
    entry.set_hexpand(true);
    // a few characters at least: the field takes the toolbar's room, it never asks for it
    entry.set_width_chars(6);
    entry.set_widget_name("search-entry");
    search.append(&entry);
    search.append(&label("Ctrl K", &["kbd"]));
    // the design's 380 px when the toolbar has room; down to the field's own minimum when it has not
    let search_holder = parts::give_way(&search, 0, SEARCH_WIDTH);
    toolbar.append(&search_holder);
    let page_label = label("", &[]);
    let page_inner = hbox(6);
    page_inner.append(&page_label);
    page_inner.append(&icon("chevdown", 8, &["muted-fg"]));
    let page_button = gtk::MenuButton::new();
    page_button.add_css_class("pagesel");
    page_button.set_widget_name("pagesel");
    page_button.set_child(Some(&page_inner));
    page_button.set_valign(gtk::Align::Center);
    page_button.set_always_show_arrow(false);
    toolbar.append(&page_button);
    let menu_button = gtk::MenuButton::new();
    menu_button.add_css_class("toolbtn");
    menu_button.set_widget_name("menu");
    menu_button.set_child(Some(&icon("list", 30, &["text2"])));
    menu_button.set_valign(gtk::Align::Center);
    menu_button.set_tooltip_text(Some(tr("Go to")));
    toolbar.append(&menu_button);
    let controls = hbox(8);
    controls.set_widget_name("controls");
    controls.set_valign(gtk::Align::Center);
    for (name, tip) in [
        ("min", tr("Minimize")),
        ("max", tr("Maximize")),
        ("close", tr("Close")),
    ] {
        let b = gtk::Button::new();
        b.add_css_class("winctl");
        b.set_widget_name(&format!("winctl-{name}"));
        if name == "close" {
            b.add_css_class("close");
        }
        b.set_child(Some(&icon(name, 16, &[])));
        b.set_tooltip_text(Some(tip));
        let win = window.clone();
        b.connect_clicked(move |_| match name {
            "min" => win.minimize(),
            "max" => {
                if win.is_maximized() {
                    win.unmaximize()
                } else {
                    win.maximize()
                }
            }
            _ => win.close(),
        });
        controls.append(&b);
    }
    toolbar.append(&controls);
    let toolbar_handle = gtk::WindowHandle::new();
    toolbar_handle.set_child(Some(&toolbar));

    // pages
    let explorer = explorer::Explorer::new(ctx.clone());
    let stack = gtk::Stack::new();
    stack.set_hhomogeneous(false);
    stack.set_vhomogeneous(false);
    stack.set_transition_type(gtk::StackTransitionType::Crossfade);
    stack.set_transition_duration(if crate::motion::reduced() { 90 } else { 180 });
    stack.set_hexpand(true);
    stack.set_vexpand(true);
    stack.add_named(&explorer.root, Some(Section::Explorer.key()));
    let first_use = first_use::FirstUse::new(ctx.clone());
    stack.add_named(&first_use.root, Some(FIRST_USE_PAGE));
    let forget = forget::Forget::new(ctx.clone());
    stack.add_named(&forget.root, Some(Section::Forget.key()));
    let extra = extra::build(&ctx);
    for (s, _, page) in &extra {
        stack.add_named(&page.root(), Some(s.key()));
    }
    for s in Section::RAIL
        .iter()
        .skip(1)
        .filter(|s| **s != Section::Forget)
        .chain([&Section::Settings])
        .filter(|s| !extra.iter().any(|(e, _, _)| e == *s))
    {
        stack.add_named(&not_yet(*s), Some(s.key()));
    }
    // the engine banner sits above every page (none of them draws its own); hidden, it takes no room
    let banner = EngineBannerUi::new();
    // the toasts sit in the toolbar's empty middle when they fit there on one line, covering nothing; otherwise just
    // under the toolbar (Shell::place_toast); clicks go through them
    let toast_box = hbox(8);
    toast_box.add_css_class("toast");
    toast_box.set_widget_name("toast");
    toast_box.set_can_target(false);
    toast_box.set_visible(false);
    let toast_label = widgets::wrapping("", &["t12"]);
    toast_label.set_max_width_chars(60);
    toast_label.set_widget_name("toast-text");
    toast_box.append(&toast_label);
    let content = vbox(10);
    content.add_css_class("content");
    content.append(&banner.root);
    content.append(&stack);

    let main = vbox(0);
    main.set_hexpand(true);
    main.append(&toolbar_handle);
    main.append(&search_row);
    main.append(&content);
    let root = hbox(0);
    root.append(&rail_handle);
    root.append(&main);

    // overlay: width watcher, toast
    let over = gtk::Overlay::new();
    over.set_child(Some(&root));
    let watcher = gtk::DrawingArea::new();
    watcher.set_can_target(false);
    watcher.set_hexpand(true);
    watcher.set_vexpand(true);
    over.add_overlay(&watcher);
    over.set_measure_overlay(&watcher, false);
    over.add_overlay(&toast_box);
    over.set_measure_overlay(&toast_box, false);
    // the content starts inside the window's 1 px border but is as wide as the window: take the border back on the far sides
    over.set_margin_end(0);
    over.set_margin_bottom(0);
    window.set_child(Some(&over));

    let shell = Rc::new(Shell {
        ctx: ctx.clone(),
        rail: rail_handle,
        nav_buttons,
        stack,
        small_icon,
        crumb,
        search,
        entry: entry.clone(),
        search_holder,
        toolbar,
        toolbar_gap,
        search_row,
        page_button,
        page_label,
        menu_button,
        section: Cell::new(Section::Explorer),
        explorer,
        first_use,
        forget,
        extra,
        banner,
        start: RefCell::new(StartAttempt::Idle),
        log_pending: Cell::new(false),
        toast_box,
        toast_label,
        over: over.clone(),
        toast_serial: Cell::new(0),
    });
    shell.build_menus();
    {
        let s = Rc::downgrade(&shell);
        shell.banner.start.connect_clicked(move |_| {
            if let Some(s) = s.upgrade() {
                *s.start.borrow_mut() = StartAttempt::Running;
                s.sync_banner();
                s.ctx.worker.send(Req::StartEngine);
            }
        });
        // "Ver o registro" is the app's action `show-log` (the button, and anything else that asks for the log)
        let s = Rc::downgrade(&shell);
        let show_log = gtk::gio::SimpleAction::new("show-log", None);
        show_log.connect_activate(move |_, _| {
            if let Some(s) = s.upgrade() {
                if !s.log_pending.replace(true) {
                    s.ctx.worker.send(Req::Log);
                }
            }
        });
        app.add_action(&show_log);
        shell.banner.log.set_action_name(Some("app.show-log"));
        // `export-json`: the export panel's "JSON" and "Export…", which opens the system's save dialog (the session's tests
        // reach the save dialog by it, through the app's actions on the session bus)
        let s = Rc::downgrade(&shell);
        let export_json = gtk::gio::SimpleAction::new("export-json", None);
        export_json.connect_activate(move |_, _| {
            if let Some(s) = s.upgrade() {
                // (the save dialog is the window's: it comes to the front with it)
                s.ctx.window.present();
                s.navigate(Section::Forget);
                s.forget.export_json();
            }
        });
        app.add_action(&export_json);
    }

    // wiring
    {
        let s = Rc::downgrade(&shell);
        *ctx.toast.borrow_mut() = Some(Rc::new(move |t, tone| {
            if let Some(s) = s.upgrade() {
                s.show_toast(t, tone);
            }
        }));
    }
    {
        let s = Rc::downgrade(&shell);
        *ctx.first_use.borrow_mut() = Some(Rc::new(move || {
            if let Some(s) = s.upgrade() {
                s.show_first_use();
            }
        }));
        let s = Rc::downgrade(&shell);
        *ctx.go.borrow_mut() = Some(Rc::new(move |sec| {
            if let Some(s) = s.upgrade() {
                s.navigate(sec);
            }
        }));
    }
    {
        let s = Rc::downgrade(&shell);
        *ctx.forget_to.borrow_mut() = Some(Rc::new(move |(target, name): (String, String)| {
            if let Some(s) = s.upgrade() {
                s.navigate(Section::Forget);
                s.forget.open_target(&target, &name);
            }
        }));
        let s = Rc::downgrade(&shell);
        *ctx.detail_to.borrow_mut() = Some(Rc::new(move |target| {
            if let Some(s) = s.upgrade() {
                s.navigate(Section::Explorer);
                s.explorer.open_detail(&target, Vec::new());
            }
        }));
    }
    {
        // the header field: 120 ms after the last key a search runs (an older answer is dropped by its generation)
        let s = Rc::downgrade(&shell);
        let pending: Rc<RefCell<Option<glib::SourceId>>> = Rc::new(RefCell::new(None));
        let p2 = pending.clone();
        entry.connect_changed(move |e| {
            if let Some(id) = p2.borrow_mut().take() {
                id.remove();
            }
            let Some(s) = s.upgrade() else { return };
            let text = e.text().to_string();
            let p3 = p2.clone();
            let id = glib::timeout_add_local_once(
                std::time::Duration::from_millis(u64::from(crate::explore::SEARCH_DELAY_MS)),
                move || {
                    p3.borrow_mut().take();
                    if !text.trim().is_empty() && s.section.get() != Section::Explorer {
                        s.navigate(Section::Explorer);
                    }
                    s.explorer.search(&text);
                },
            );
            *p2.borrow_mut() = Some(id);
        });
    }
    for (sec, b, _) in &shell.nav_buttons {
        let s = Rc::downgrade(&shell);
        let sec = *sec;
        b.connect_clicked(move |_| {
            if let Some(s) = s.upgrade() {
                s.navigate(sec);
            }
        });
    }
    {
        // Ctrl K: the search field, from anywhere in the window
        let s = Rc::downgrade(&shell);
        let sc = gtk::ShortcutController::new();
        sc.set_scope(gtk::ShortcutScope::Global);
        sc.add_shortcut(gtk::Shortcut::new(
            gtk::ShortcutTrigger::parse_string("<Control>k"),
            Some(gtk::CallbackAction::new(move |_, _| {
                if let Some(s) = s.upgrade() {
                    s.focus_search();
                }
                glib::Propagation::Stop
            })),
        ));
        window.add_controller(sc);
    }
    {
        // the narrow search row follows the page on screen: the results have it, a detail or the first use not
        let s = Rc::downgrade(&shell);
        shell.stack.connect_visible_child_name_notify(move |_| {
            if let Some(s) = s.upgrade() {
                s.place_search(s.ctx.layout.get() == Layout::Wide);
            }
        });
        let s = Rc::downgrade(&shell);
        shell.explorer.connect_page_changed(move || {
            if let Some(s) = s.upgrade() {
                s.place_search(s.ctx.layout.get() == Layout::Wide);
            }
        });
    }
    {
        let s = Rc::downgrade(&shell);
        watcher.connect_resize(move |_, width, _| {
            if let Some(s) = s.upgrade() {
                let l = Layout::of(width);
                s.explorer.set_width(width);
                if l != s.ctx.layout.get() {
                    let s2 = s.clone();
                    glib::idle_add_local_once(move || s2.apply_layout(l));
                }
            }
        });
    }
    {
        let s = Rc::downgrade(&shell);
        glib::spawn_future_local(async move {
            while let Ok(r) = answers.recv().await {
                let Some(s) = s.upgrade() else { break };
                s.dispatch(r);
            }
        });
    }
    {
        // the engine is polled only while the window is visible and active: a closed or minimised window sends
        // nothing, so it never keeps alive a service that would exit by itself after 10 minutes
        let s = Rc::downgrade(&shell);
        glib::timeout_add_seconds_local(probe_interval(), move || {
            let Some(s) = s.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if s.ctx.window.is_visible() && s.ctx.window.is_active() {
                s.ctx.refresh();
            }
            glib::ControlFlow::Continue
        });
    }

    if std::env::var_os("KALANGO_MIND_DEBUG_WIDTH").is_some() {
        let win = window.clone();
        glib::timeout_add_seconds_local_once(4, move || {
            fn walk(w: &gtk::Widget, depth: usize) {
                let (min, nat, _, _) = w.measure(gtk::Orientation::Horizontal, -1);
                if min > 440 {
                    eprintln!(
                        "{:depth$}{} {:?} min={min} nat={nat} vis={}",
                        "",
                        w.type_().name(),
                        w.css_classes(),
                        w.is_visible(),
                        depth = depth * 2
                    );
                }
                let mut c = w.first_child();
                while let Some(ch) = c {
                    if ch.is_visible() {
                        walk(&ch, depth + 1);
                    }
                    c = ch.next_sibling();
                }
            }
            eprintln!("window {}x{}", win.width(), win.height());
            walk(win.upcast_ref(), 0);
        });
    }
    shell.apply_layout(ctx.layout.get());
    shell.open_at(Some(start.unwrap_or(Section::Explorer)), fact);
    {
        // a second `kalango-mind-app --section …` while this window is open lands here (main.rs: the app handles the
        // command line of the call that only forwards it)
        let s = Rc::downgrade(&shell);
        OPEN_AT.with(|o| {
            *o.borrow_mut() = Some(Rc::new(move |section, fact| {
                if let Some(s) = s.upgrade() {
                    s.open_at(section, fact);
                }
            }))
        });
    }
    // only for the captures and tests: open on the first-use page
    if std::env::var_os("KALANGO_MIND_PRIMEIRO_USO").is_some() {
        shell.show_first_use();
    }
    // only in a test build (`--features test-hooks`, or the unit tests' build, which compiles it for the lint; never the
    // released binary: a click here acts for the person, and
    // "Aprovar na memória" is a click only the person may make), once the window is up: one of the app's actions
    // (`KALANGO_MIND_TEST_ACTION=export-json`, as the session's tests ask on the bus), or a click on a named button
    // (`KALANGO_MIND_TEST_CLICK=btn-log`: "Ver o registro" on the banner), as soon as it shows
    #[cfg(any(test, feature = "test-hooks"))]
    if let Some(name) = std::env::var("KALANGO_MIND_TEST_ACTION")
        .ok()
        .filter(|t| !t.trim().is_empty())
    {
        let app = app.clone();
        glib::timeout_add_local_once(std::time::Duration::from_millis(300), move || {
            app.activate_action(name.trim(), None);
        });
    }
    #[cfg(any(test, feature = "test-hooks"))]
    if let Some(name) = std::env::var("KALANGO_MIND_TEST_CLICK")
        .ok()
        .filter(|t| !t.trim().is_empty())
    {
        let window = shell.ctx.window.clone();
        glib::timeout_add_local(std::time::Duration::from_millis(100), move || {
            match crate::capture::named_button(&window, name.trim()) {
                Some(b) => {
                    b.emit_clicked();
                    glib::ControlFlow::Break
                }
                None => glib::ControlFlow::Continue,
            }
        });
    }
    // only in a test build too: a node picked or a step clicked in the graph (`KALANGO_MIND_TEST_GRAFO`)
    #[cfg(any(test, feature = "test-hooks"))]
    graph::test_hook(&shell.ctx.window);
    // only for the captures: a toast on open, to see where toasts sit over a page
    if let Some(t) = std::env::var("KALANGO_MIND_AVISO_DE_TESTE")
        .ok()
        .filter(|t| !t.trim().is_empty())
    {
        shell.show_toast(&t, Tone::Ok);
    }
    // only for the captures: the tooltip of the widget named here, drawn where it would open, to see the tooltips'
    // look without a pointer
    if let Some(name) = std::env::var("KALANGO_MIND_DICA_DE_TESTE")
        .ok()
        .filter(|t| !t.trim().is_empty())
    {
        show_tooltip_sample(&over, &name);
    }
    ctx.refresh();
    window.present();
    // the shell lives as long as the window (its callbacks hold weak references)
    std::mem::forget(shell);
    window
}

/// Capture aid (`KALANGO_MIND_DICA_DE_TESTE=<widget name>`): once the page has its data, the tooltip of that widget
/// drawn under it, inside the window. A real tooltip is a surface of its own that an in-window capture does not see;
/// this one is a `tooltip` node with the same child (`box` › `label`) under the same window, so the same rules draw
/// it. Says on stderr when the widget is not on screen or has no tooltip.
fn show_tooltip_sample(over: &gtk::Overlay, name: &str) {
    fn find(w: &gtk::Widget, name: &str) -> Option<gtk::Widget> {
        if w.widget_name() == name && w.is_mapped() {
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
    let over = over.clone();
    let name = name.to_owned();
    glib::timeout_add_local_once(std::time::Duration::from_millis(1500), move || {
        let root: gtk::Widget = over.clone().upcast();
        let Some((text, bounds)) =
            find(&root, &name).and_then(|w| Some((w.tooltip_text()?, w.compute_bounds(&root)?)))
        else {
            eprintln!("kalango-mind-app: {name} is not on screen or has no tooltip");
            return;
        };
        let tip = gtk::Box::builder()
            .css_name("tooltip")
            .css_classes(["background"])
            .halign(gtk::Align::Start)
            .valign(gtk::Align::Start)
            .can_target(false)
            .build();
        tip.set_widget_name("tooltip-sample");
        let inner = hbox(0);
        let l = gtk::Label::new(Some(&text));
        l.set_wrap(true);
        l.set_max_width_chars(70);
        l.set_xalign(0.0);
        inner.append(&l);
        tip.append(&inner);
        over.add_overlay(&tip);
        // where GTK opens it: under the widget, inside the window
        let (_, nat) = tip.preferred_size();
        let room = over.width() - nat.width() - 4;
        tip.set_margin_start((bounds.x() as i32).clamp(0, room.max(0)));
        tip.set_margin_top((bounds.y() + bounds.height()) as i32 + 4);
    });
}

/// A destination whose screen is not built yet: said plainly, never with made-up data.
fn not_yet(s: Section) -> gtk::Box {
    let b = vbox(12);
    b.add_css_class("state-area");
    b.set_vexpand(true);
    b.set_hexpand(true);
    let inner = vbox(12);
    inner.set_valign(gtk::Align::Center);
    inner.set_halign(gtk::Align::Center);
    inner.set_vexpand(true);
    let ic = hbox(0);
    ic.add_css_class("state-icon");
    ic.set_halign(gtk::Align::Center);
    ic.append(&icon("spark", 24, &["accent-fg"]));
    inner.append(&ic);
    let t = label(s.title(), &["state-title"]);
    t.set_halign(gtk::Align::Center);
    inner.append(&t);
    let x = widgets::wrapping(
        tr("This screen is not in this version yet. What it needs from the engine is not there either."),
        &["state-text"],
    );
    x.set_justify(gtk::Justification::Center);
    x.set_max_width_chars(48);
    inner.append(&x);
    b.append(&inner);
    b
}

impl Shell {
    fn build_menus(self: &Rc<Self>) {
        // the page selector (narrow) and the menu (wide) list every destination
        let mk = |button: &gtk::MenuButton| {
            let pop = gtk::Popover::new();
            pop.set_has_arrow(false);
            let col = vbox(2);
            for s in Section::RAIL.iter().copied().chain([Section::Settings]) {
                let item = gtk::Button::new();
                item.add_css_class("menuitem");
                item.add_css_class("flat");
                let row = hbox(10);
                row.append(&icon(s.icon(), 16, &["text2"]));
                let l = label(s.title(), &[]);
                l.set_halign(gtk::Align::Start);
                row.append(&l);
                item.set_child(Some(&row));
                let me = Rc::downgrade(self);
                let pop2 = pop.clone();
                item.connect_clicked(move |_| {
                    pop2.popdown();
                    if let Some(me) = me.upgrade() {
                        me.navigate(s);
                    }
                });
                col.append(&item);
            }
            pop.set_child(Some(&col));
            button.set_popover(Some(&pop));
        };
        mk(&self.page_button);
        mk(&self.menu_button);
    }

    /// Opens a section and, maybe, a fact (`--section`, `--fact`): the fact's detail in the Explorer, or the timeline /
    /// "why" pages on it. With neither, nothing moves.
    fn open_at(self: &Rc<Self>, start: Option<Section>, fact: Option<String>) {
        let Some(section) = start.or(fact.as_ref().map(|_| Section::Explorer)) else {
            return;
        };
        *self.ctx.fact.borrow_mut() = fact.clone();
        self.navigate(section);
        if let (Some(f), Section::Explorer) = (&fact, section) {
            self.ctx.open_detail(f);
        }
        // (what the call tests read: the page the window shows now)
        #[cfg(any(test, feature = "test-hooks"))]
        eprintln!(
            "kalango-mind-app: página {}",
            self.stack.visible_child_name().unwrap_or_default()
        );
    }

    fn navigate(self: &Rc<Self>, s: Section) {
        self.section.set(s);
        self.stack.set_visible_child_name(s.key());
        if s == Section::Forget {
            self.forget.show();
        }
        for (e, _, page) in &self.extra {
            if *e == s {
                page.show();
            }
        }
        for (sec, b, marker) in &self.nav_buttons {
            // "Por quê" belongs to the Explorer in the rail
            let on = *sec
                == if s == Section::Why {
                    Section::Explorer
                } else {
                    s
                };
            marker.set_visible(on);
            if on {
                b.add_css_class("selected");
            } else {
                b.remove_css_class("selected");
            }
        }
        let crumb = if s == Section::Why {
            Section::Explorer
        } else {
            s
        };
        self.crumb.set_text(&format!("›  {}", crumb.title()));
        self.page_label.set_text(crumb.title());
        self.place_search(self.ctx.layout.get() == Layout::Wide);
    }

    fn show_first_use(self: &Rc<Self>) {
        self.stack.set_visible_child_name(FIRST_USE_PAGE);
        self.first_use.show();
    }

    fn apply_layout(self: &Rc<Self>, l: Layout) {
        self.ctx.layout.set(l);
        let wide = l == Layout::Wide;
        self.rail.set_visible(wide);
        self.small_icon.set_visible(!wide);
        self.crumb.set_visible(wide);
        self.place_search(wide);
        self.menu_button.set_visible(wide);
        self.page_button.set_visible(!wide);
        if wide {
            self.ctx.window.remove_css_class("narrow");
        } else {
            self.ctx.window.add_css_class("narrow");
        }
        self.banner.set_layout(l);
        self.explorer.set_layout(l);
        self.first_use.set_layout(l);
        self.forget.set_layout(l);
        for (_, _, page) in &self.extra {
            page.set_layout(l);
        }
    }

    /// The search field sits in the toolbar when wide and in its own row under it when narrow (as in the design).
    fn place_search(&self, wide: bool) {
        let holder = &self.search_holder;
        let want: gtk::Box = if wide {
            self.toolbar.clone()
        } else {
            self.search_row.clone()
        };
        if holder.parent().as_ref() != Some(want.upcast_ref()) {
            if let Some(p) = holder.parent().and_then(|p| p.downcast::<gtk::Box>().ok()) {
                p.remove(holder);
            }
            if wide {
                self.toolbar
                    .insert_child_after(holder, Some(&self.toolbar_gap));
            } else {
                self.search_row.append(holder);
            }
        }
        // wide: the design's width when there is room (the gap before it takes the rest); narrow: the whole row
        self.search.set_hexpand(!wide);
        holder.set_hexpand(!wide);
        parts::set_give_way(holder, 0, if wide { SEARCH_WIDTH } else { -1 });
        self.search_row
            .set_visible(!wide && self.results_on_screen());
    }

    /// Whether the Explorador's results are on screen: the only narrow page the design gives the search row (its
    /// state pages, the fact's detail, the first use and every other page have none).
    fn results_on_screen(&self) -> bool {
        matches!(
            &*self.ctx.state.borrow(),
            EngineState::Ready { empty: false }
        ) && self.section.get() == Section::Explorer
            && self.stack.visible_child_name().as_deref() == Some(Section::Explorer.key())
            && self.explorer.shows_results()
    }

    /// Ctrl K: the search field. On a narrow window only the results have it, so from anywhere else (with data) it
    /// leads back to them first, as typing in it would.
    fn focus_search(self: &Rc<Self>) {
        let wide = self.ctx.layout.get() == Layout::Wide;
        let ready = matches!(
            &*self.ctx.state.borrow(),
            EngineState::Ready { empty: false }
        );
        if !wide && ready && !self.results_on_screen() {
            self.navigate(Section::Explorer);
            self.explorer.back_to_results();
            self.place_search(wide);
        }
        self.entry.grab_focus();
    }

    fn dispatch(self: &Rc<Self>, r: Resp) {
        match r {
            Resp::Probe { generation, result } => {
                // an answer that is not the newest request's is old news
                if generation != self.ctx.generation.get() {
                    return;
                }
                let state = EngineState::from_probe(&result);
                *self.ctx.probe.borrow_mut() = result.ok();
                *self.ctx.state.borrow_mut() = state.clone();
                // once the engine answers, an old failed start is history
                if state.is_ready() && matches!(*self.start.borrow(), StartAttempt::Failed(_)) {
                    *self.start.borrow_mut() = StartAttempt::Idle;
                }
                self.sync_banner();
                self.explorer.set_state(&state);
                self.place_search(self.ctx.layout.get() == Layout::Wide);
                self.forget.set_state(&state);
                for (_, _, page) in &self.extra {
                    page.set_state(&state);
                }
            }
            Resp::Searched {
                generation,
                query,
                result,
            } => self.explorer.on_searched(generation, &query, result),
            Resp::Shown {
                generation,
                slot,
                result,
            } => self.explorer.on_shown(generation, slot, result.map(|n| *n)),
            Resp::Scan(scan) => self.first_use.on_scan(scan),
            Resp::Applied(r) => {
                if let Ok(Some(report)) = &r {
                    *self.ctx.imported.borrow_mut() = Some(report.clone());
                }
                self.first_use.on_applied(r)
            }
            Resp::ForgetPreview {
                generation,
                target,
                result,
            } => self.forget.on_preview(generation, &target, result),
            Resp::ForgetDone { generation, result } => self.forget.on_forgotten(generation, result),
            Resp::ExportDone { generation, result } => self.forget.on_exported(generation, result),
            Resp::Page {
                page,
                generation,
                payload,
            } => {
                if let Some((_, _, p)) = self.extra.iter().find(|(_, k, _)| *k == page) {
                    p.on_answer(generation, payload);
                    return;
                }
                let h = self
                    .ctx
                    .handlers
                    .borrow()
                    .iter()
                    .find(|(k, _)| *k == page)
                    .map(|(_, f)| f.clone());
                if let Some(f) = h {
                    f(generation, payload);
                }
            }
            Resp::Log(r) => self.open_log(r),
            Resp::EngineStarted(r) => {
                // a failure stays written in the banner (a toast would be gone in 4 s)
                *self.start.borrow_mut() = match r {
                    Ok(()) => {
                        self.ctx.toast(tr("The engine is running."), Tone::Ok);
                        StartAttempt::Idle
                    }
                    Err(e) => StartAttempt::Failed(e),
                };
                self.sync_banner();
                self.ctx.refresh();
            }
        }
    }

    fn sync_banner(&self) {
        self.banner
            .show(&self.ctx.state.borrow(), &self.start.borrow());
    }

    /// The engine's log, opened in the person's editor (`crate::daemon::log_to_show`: the file this window's engine
    /// writes, or the journal when the socket started it); said plainly when there is none or it cannot be read, and
    /// beside the file when the journal, which may be newer, could not be read.
    fn open_log(&self, found: Result<crate::daemon::LogFound, String>) {
        self.log_pending.set(false);
        match found {
            Ok(crate::daemon::LogFound {
                path: Some(path),
                journal_error,
            }) => {
                let file = gtk::gio::File::for_path(path);
                gtk::FileLauncher::new(Some(&file)).launch(
                    Some(&self.ctx.window),
                    gtk::gio::Cancellable::NONE,
                    |_| {},
                );
                if let Some(e) = journal_error {
                    self.ctx.toast(
                        &crate::i18n::trf(
                            "Opened the window's own log, which may not be the newest: {error}",
                            &[("error", e)],
                        ),
                        Tone::Error,
                    );
                }
            }
            Ok(crate::daemon::LogFound { path: None, .. }) => self.ctx.toast(
                tr("There is no log of the engine on this account yet."),
                Tone::Info,
            ),
            Err(e) => self.ctx.toast(
                &crate::i18n::trf("Could not read the engine's log: {error}", &[("error", e)]),
                Tone::Error,
            ),
        }
    }

    /// In the toolbar's empty middle (between the breadcrumb and the search) when the toast fits there on one line,
    /// covering nothing; otherwise (a narrow window) just under the toolbar, over the page's title for its 4 s, and
    /// never over the bar of buttons at the foot (decision bars, "Confirmar").
    fn place_toast(&self) {
        let b = &self.toast_box;
        self.toast_label.set_max_width_chars(200);
        // a measure counts the widget's own margins: the last toast's spot must not make this one look wider
        b.set_margin_start(0);
        b.set_margin_end(0);
        b.set_margin_top(0);
        b.set_margin_bottom(0);
        let (_, w, _, _) = b.measure(gtk::Orientation::Horizontal, -1);
        let (_, h, _, _) = b.measure(gtk::Orientation::Vertical, w);
        let gap = self.toolbar_gap.compute_bounds(&self.over);
        let bar = self.toolbar.compute_bounds(&self.over);
        let spot = match (gap, bar) {
            (Some(g), Some(t)) if self.toolbar_gap.is_drawable() => {
                vm::toast_spot((g.x(), g.width()), (t.y(), t.height()), (w, h))
            }
            _ => None,
        };
        match spot {
            Some((x, y)) => {
                b.set_halign(gtk::Align::Start);
                b.set_valign(gtk::Align::Start);
                b.set_margin_start(x);
                b.set_margin_top(y);
            }
            None => {
                // under the toolbar, over the page's title: never over the bar of buttons the person acts on next
                self.toast_label.set_max_width_chars(60);
                b.set_halign(gtk::Align::Center);
                b.set_valign(gtk::Align::Start);
                b.set_margin_start(12);
                b.set_margin_end(12);
                b.set_margin_top(bar.map_or(56, |t| (t.y() + t.height()) as i32 + 8));
            }
        }
    }

    fn show_toast(self: &Rc<Self>, text: &str, tone: Tone) {
        self.toast_label.set_text(text);
        for c in ["ok", "warn", "error", "info", "accent"] {
            self.toast_box.remove_css_class(c);
        }
        self.toast_box.add_css_class(tone.class());
        self.toast_box.set_visible(true);
        self.place_toast();
        let serial = self.toast_serial.get() + 1;
        self.toast_serial.set(serial);
        let s = Rc::downgrade(self);
        glib::timeout_add_seconds_local_once(4, move || {
            if let Some(s) = s.upgrade() {
                if s.toast_serial.get() == serial {
                    s.toast_box.set_visible(false);
                }
            }
        });
    }
}
