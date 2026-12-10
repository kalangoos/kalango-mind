//! "Primeiro uso": choose the vault, bring the current Memory in, and let the engine set up. The folders are looked
//! at by the worker (never on the GTK thread); "Começar" sends the plan of [`crate::first_use`] and waits for the
//! answer. Measures: the design's page "39 · Kalango Mind · Primeiro uso" (wide column of 560 px, narrow fills).

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::prelude::*;

use super::widgets::{self, button, hbox, icon, label, vbox, Kind};
use super::{Ctx, Layout, Section};
use crate::first_use::{self, MemoryInfo, Scan, VaultCandidate, VaultKind};
use crate::i18n::{tr, trf};
use crate::vm::Tone;
use crate::worker::Req;

pub struct FirstUse {
    pub root: gtk::Box,
    ctx: Rc<Ctx>,
    page: gtk::Box,
    /// The three steps: in as many columns as fit (three, two with the promises under them, or one).
    steps: gtk::Grid,
    vault_card: gtk::Box,
    memory_card: gtk::Box,
    promises: gtk::Box,
    bar: gtk::Box,
    foot_note: gtk::Label,
    other: gtk::Button,
    logo: gtk::Image,
    head: gtk::Box,
    other_link: gtk::Button,
    title: gtk::Label,
    sub_long: gtk::Label,
    sub_short: gtk::Label,
    scroller: gtk::ScrolledWindow,
    layout: Cell<Layout>,
    /// The page's width (0 until it is first allocated: the compact arrangement until then).
    width: Cell<i32>,
    /// How the steps are placed now: their columns, 0 for the narrow column (-1 before the first placing).
    arrangement: Cell<i32>,
    choices: gtk::Box,
    /// The candidates in the order of the rows, with their radio.
    rows: RefCell<Vec<(VaultCandidate, gtk::CheckButton, gtk::Box)>>,
    memory_box: gtk::Box,
    memory_switch: gtk::Switch,
    memory: RefCell<Option<MemoryInfo>>,
    start: gtk::Button,
    later: gtk::Button,
    busy: Cell<bool>,
    home: std::path::PathBuf,
}

/// A step card's column, the least it gets before the steps go to fewer columns.
const STEP_MIN: i32 = 280;
const STEP_GAP: i32 = 12;
/// The page's side margins: the design's 40 px, 20 px when the page is narrower than [`ROOMY`].
const SIDE_WIDE: i32 = 40;
const SIDE_TIGHT: i32 = 20;
const ROOMY: i32 = 1000;

fn step(n: u32, title: &str) -> gtk::Box {
    let h = hbox(8);
    let badge = label(&n.to_string(), &["step-badge"]);
    badge.set_xalign(0.5);
    badge.set_halign(gtk::Align::Center);
    badge.set_valign(gtk::Align::Center);
    h.append(&badge);
    // the title wraps in a narrow column instead of setting its minimum width
    let t = label(title, &["fu-step-title", "semibold"]);
    t.set_wrap(true);
    t.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    t.set_xalign(0.0);
    h.append(&t);
    h
}

/// "VAI" / "NUNCA": a coloured heading and its lines, each with a small mark.
/// One promise list. An item with a marker is a promise for later (a chip says when, its tooltip why), so
/// the list never claims today what the engine does not do yet.
fn promise_block(
    head: &str,
    tone: &str,
    mark: &'static str,
    items: &[(&str, Option<(&str, &str)>)],
) -> gtk::Box {
    let col = vbox(6);
    col.append(&label(head, &["fu-promise", tone]));
    for (it, later) in items {
        let row = hbox(6);
        row.append(&icon(mark, 8, &[tone]));
        let text = widgets::wrapping(it, &["t12", "text2"]);
        text.set_hexpand(false);
        row.append(&text);
        if let Some((when, why)) = later {
            // a dim word on the same line, not a chip: the list keeps the design's line height
            let m = label(&format!("· {when}"), &["t11", "dim"]);
            m.set_widget_name("soon");
            m.set_tooltip_text(Some(why));
            m.set_valign(gtk::Align::Center);
            row.append(&m);
        }
        col.append(&row);
    }
    col
}

fn card() -> gtk::Box {
    let c = vbox(10);
    c.add_css_class("card");
    c.add_css_class("fu-card");
    c
}

impl FirstUse {
    pub fn new(ctx: Rc<Ctx>) -> Rc<FirstUse> {
        let home = std::env::var_os("HOME")
            .map(std::path::PathBuf::from)
            .unwrap_or_default();
        let root = vbox(0);
        root.set_hexpand(true);
        root.set_vexpand(true);
        root.set_widget_name("first-use");

        let page = vbox(20);
        page.set_widget_name("fu-page");
        let head = vbox(10);
        head.set_widget_name("fu-head");
        let logo = super::app_icon(56);
        logo.set_halign(gtk::Align::Start);
        head.append(&logo);
        let title = widgets::wrapping(tr("Welcome to Kalango Mind"), &["fu-title"]);
        title.set_widget_name("fu-title");
        head.append(&title);
        let sub_long = widgets::wrapping(
            tr("The system's mind: what your agents know, where it came from and why. Fact, hypothesis and confirmed never mix."),
            &["fu-sub"],
        );
        let sub_short = widgets::wrapping(
            tr("What your agents know, where it came from and why."),
            &["fu-sub"],
        );
        for l in [&sub_long, &sub_short] {
            widgets::line_height(l, 17);
        }
        head.append(&sub_long);
        head.append(&sub_short);
        page.append(&head);

        // the steps: as many columns as fit when wide, a column when narrow
        let steps = gtk::Grid::new();
        steps.set_column_homogeneous(true);
        steps.set_column_spacing(STEP_GAP as u32);
        steps.set_row_spacing(STEP_GAP as u32);
        steps.set_widget_name("fu-steps");

        // step 1: the vault
        let c1 = card();
        c1.set_widget_name("step-vault");
        let step1 = step(1, tr("Choose the vault"));
        let other_link = gtk::Button::with_label(tr("Choose another folder…"));
        other_link.add_css_class("link");
        other_link.set_widget_name("btn-other-folder-link");
        other_link.set_halign(gtk::Align::End);
        other_link.set_hexpand(true);
        step1.append(&other_link);
        c1.append(&step1);
        let choices = vbox(10);
        c1.append(&choices);
        let other = button(tr("Choose another folder…"), Kind::Flat);
        other.set_halign(gtk::Align::Start);
        other.set_widget_name("btn-other-folder");
        c1.append(&widgets::wrapping(
            tr("Your notes stay read-only. The engine writes only in Kalango/."),
            &["muted", "t11"],
        ));
        c1.set_valign(gtk::Align::Start);

        // step 2: the Memory
        let c2 = card();
        c2.set_widget_name("step-memory");
        c2.append(&step(2, tr("Bring in the current Memory")));
        let memory_box = vbox(10);
        c2.append(&memory_box);
        let memory_switch = gtk::Switch::new();
        memory_switch.set_valign(gtk::Align::Center);
        memory_switch.set_active(true);
        c2.set_valign(gtk::Align::Start);

        // step 3 (wide only): what the engine will and will not do
        let c3 = card();
        c3.set_widget_name("step-promises");
        c3.set_spacing(12);
        c3.append(&step(3, tr("What the engine will and will not do")));
        c3.append(&promise_block(
            tr("WILL"),
            "ok-fg",
            "check",
            &[
                (
                    tr("Read the vault and the conversations to propose facts"),
                    None,
                ),
                (
                    tr("Show the source of everything and the confidence calculation"),
                    None,
                ),
                (
                    tr("Give the machine and the GPU back when you use them"),
                    Some((
                        tr("in a later version"),
                        tr("The engine does not watch how you use the machine yet."),
                    )),
                ),
                (tr("Forget for real when you ask"), None),
            ],
        ));
        c3.append(&promise_block(
            tr("NEVER"),
            "error-fg",
            "close",
            &[
                (tr("Keep passwords, tokens or keys"), None),
                (
                    tr("Turn outside content into a rule or an instruction"),
                    None,
                ),
                (tr("Confirm anything without you"), None),
                (tr("Send data out of this machine"), None),
            ],
        ));
        c3.set_valign(gtk::Align::Start);
        page.append(&steps);

        let scroller = gtk::ScrolledWindow::new();
        scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scroller.set_vexpand(true);
        scroller.set_hexpand(true);
        scroller.set_child(Some(&page));

        // the buttons: in the page when wide, at the foot of the window when narrow
        let bar = hbox(8);
        bar.set_widget_name("fu-bar");
        let start = button(tr("Start"), Kind::Primary);
        start.set_widget_name("btn-start");
        let later = button(tr("Later"), Kind::Flat);
        later.set_widget_name("btn-later");
        bar.append(&start);
        bar.append(&later);
        // it wraps (right-aligned) when the bar is narrow instead of setting the page's minimum width
        let foot_note = widgets::wrapping(
            tr("It takes a few minutes; you can use the machine meanwhile."),
            &["muted", "t11"],
        );
        foot_note.set_max_width_chars(1);
        foot_note.set_xalign(1.0);

        let me = Rc::new(FirstUse {
            root,
            ctx,
            page,
            steps,
            vault_card: c1,
            memory_card: c2,
            promises: c3,
            bar,
            foot_note,
            other: other.clone(),
            logo,
            head,
            other_link: other_link.clone(),
            title,
            sub_long,
            sub_short,
            scroller,
            layout: Cell::new(Layout::Wide),
            width: Cell::new(0),
            arrangement: Cell::new(-1),
            choices,
            rows: RefCell::new(Vec::new()),
            memory_box,
            memory_switch,
            memory: RefCell::new(None),
            start,
            later,
            busy: Cell::new(false),
            home,
        });
        {
            let w = Rc::downgrade(&me);
            me.start.connect_clicked(move |_| {
                if let Some(me) = w.upgrade() {
                    me.begin();
                }
            });
            let w = Rc::downgrade(&me);
            me.later.connect_clicked(move |_| {
                if let Some(me) = w.upgrade() {
                    me.ctx.go(Section::Explorer);
                }
            });
            let w = Rc::downgrade(&me);
            let w2 = w.clone();
            me.other_link.connect_clicked(move |_| {
                if let Some(me) = w2.upgrade() {
                    me.pick_folder();
                }
            });
            other.connect_clicked(move |_| {
                if let Some(me) = w.upgrade() {
                    me.pick_folder();
                }
            });
        }
        let w = Rc::downgrade(&me);
        me.root
            .append(&super::approve::watch_width(&me.scroller, move |width| {
                if let Some(me) = w.upgrade() {
                    me.width.set(width);
                    me.place();
                }
            }));
        me.set_scanning();
        me
    }

    pub fn set_layout(&self, l: Layout) {
        self.layout.set(l);
        let wide = l == Layout::Wide;
        let (top, bottom, gap) = if wide { (30, 20, 20) } else { (10, 4, 12) };
        self.page.set_margin_top(top);
        self.page.set_margin_bottom(bottom);
        self.page.set_spacing(gap);
        self.logo.set_pixel_size(if wide { 56 } else { 40 });
        widgets::line_height(&self.title, if wide { 34 } else { 24 });
        widgets::line_height(&self.sub_short, if wide { 17 } else { 16 });
        self.place();
        self.promises.set_visible(wide);
        self.other_link.set_visible(!wide);
        self.head.set_spacing(if wide { 10 } else { 8 });
        self.sub_long.set_visible(wide);
        self.sub_short.set_visible(!wide);
        self.foot_note.set_visible(wide);
        // the bar moves: into the page when wide, under the scroll when narrow
        if let Some(p) = self
            .bar
            .parent()
            .and_then(|p| p.downcast::<gtk::Box>().ok())
        {
            p.remove(&self.bar);
        }
        if let Some(p) = self
            .foot_note
            .parent()
            .and_then(|p| p.downcast::<gtk::Box>().ok())
        {
            p.remove(&self.foot_note);
        }
        // "Choose another folder…" sits in the bar when wide (the design leaves that room empty) and in the card when narrow
        if let Some(p) = self
            .other
            .parent()
            .and_then(|p| p.downcast::<gtk::Box>().ok())
        {
            p.remove(&self.other);
        }
        if wide {
            self.bar.append(&self.other);
            self.bar.append(&self.foot_note);
            self.page.append(&self.bar);
            self.bar.set_margin_start(0);
            self.bar.set_margin_end(0);
            self.bar.set_margin_bottom(0);
        } else {
            self.root.append(&self.bar);
            self.bar.set_margin_start(0);
            self.bar.set_margin_end(0);
            self.bar.set_margin_bottom(0);
            self.start.set_hexpand(true);
        }
        if wide {
            self.start.set_hexpand(false);
        }
    }

    /// Fits the page to its width: the steps in three columns while each keeps [`STEP_MIN`], in two with the
    /// promises under them, or in one; the design's side margins while the page is [`ROOMY`]. Narrow: one column
    /// without the promises, the page almost to the edges.
    fn place(&self) {
        let wide = self.layout.get() == Layout::Wide;
        let width = self.width.get();
        let side = match (wide, width >= ROOMY) {
            (false, _) => 4,
            (true, true) => SIDE_WIDE,
            (true, false) => SIDE_TIGHT,
        };
        self.page.set_margin_start(side);
        self.page.set_margin_end(side);
        let room = width - 2 * side;
        let columns = if !wide {
            1
        } else if room >= 3 * STEP_MIN + 2 * STEP_GAP {
            3
        } else if room >= 2 * STEP_MIN + STEP_GAP {
            2
        } else {
            1
        };
        // 0: the narrow column, without the promises
        let arrangement = if wide { columns } else { 0 };
        if self.arrangement.replace(arrangement) == arrangement {
            return;
        }
        let cards = [&self.vault_card, &self.memory_card, &self.promises];
        for c in cards {
            if c.parent().is_some() {
                self.steps.remove(c);
            }
        }
        // (column, row, columns it spans) of each card
        let places: [(i32, i32, i32); 3] = match arrangement {
            3 => [(0, 0, 1), (1, 0, 1), (2, 0, 1)],
            2 => [(0, 0, 1), (1, 0, 1), (0, 1, 2)],
            _ => [(0, 0, 1), (0, 1, 1), (0, 2, 1)],
        };
        let shown = if wide { 3 } else { 2 };
        for (c, (x, y, span)) in cards.into_iter().zip(places).take(shown) {
            self.steps.attach(c, x, y, span, 1);
        }
    }

    /// The page opens: look at the folders again (the worker does it).
    pub fn show(&self) {
        if self.busy.get() {
            return;
        }
        self.set_scanning();
        self.ctx.anims.fade_in(&self.root);
        self.ctx.worker.send(Req::Scan);
    }

    fn set_scanning(&self) {
        widgets::clear(&self.choices);
        widgets::clear(&self.memory_box);
        self.rows.borrow_mut().clear();
        self.choices
            .append(&label(tr("Looking for vaults…"), &["muted", "t12"]));
        self.start.set_sensitive(false);
    }

    /// The worker's answer.
    pub fn on_scan(self: &Rc<Self>, scan: Scan) {
        widgets::clear(&self.choices);
        self.rows.borrow_mut().clear();
        let mut all = scan.vaults.clone();
        all.push(scan.new_vault.clone());
        let first_group: Rc<RefCell<Option<gtk::CheckButton>>> = Rc::new(RefCell::new(None));
        for (i, c) in all.into_iter().enumerate() {
            self.add_choice(c, i == 0, &first_group);
        }
        self.show_memory(scan.memory);
        self.start.set_sensitive(true);
    }

    fn add_choice(
        self: &Rc<Self>,
        c: VaultCandidate,
        selected: bool,
        group: &Rc<RefCell<Option<gtk::CheckButton>>>,
    ) {
        let row = hbox(10);
        row.add_css_class("choice");
        row.set_widget_name(match c.kind {
            VaultKind::New => "choice-new",
            _ => "choice",
        });
        let radio = gtk::CheckButton::new();
        radio.add_css_class("mindradio");
        radio.set_valign(gtk::Align::Center);
        let first = group.borrow().clone();
        match first {
            Some(first) => radio.set_group(Some(&first)),
            None => *group.borrow_mut() = Some(radio.clone()),
        }
        row.append(&radio);
        row.append(&icon(
            if c.kind == VaultKind::New {
                "plus"
            } else {
                "folder"
            },
            16,
            &[if c.kind == VaultKind::New {
                "muted-fg"
            } else {
                "cream-fg"
            }],
        ));
        let col = vbox(2);
        col.set_hexpand(true);
        let (title, class): (String, &[&str]) = if c.kind == VaultKind::New {
            (tr("Create a new vault").to_owned(), &["t12", "medium"])
        } else {
            (
                first_use::display_path(&c.path, &self.home),
                &["mono", "medium"],
            )
        };
        let tl = widgets::ellipsized(&title, class);
        widgets::line_height(&tl, if c.kind == VaultKind::New { 15 } else { 16 });
        col.append(&tl);
        let sub = match c.kind {
            VaultKind::Obsidian if c.notes > 0 => trf(
                "Obsidian detected · {n} notes · .obsidian/app.json",
                &[("n", count_text(c.notes))],
            ),
            VaultKind::Obsidian | VaultKind::Chosen => tr("Folder you chose").to_owned(),
            VaultKind::Markdown => trf("{n} Markdown notes", &[("n", count_text(c.notes))]),
            VaultKind::New => tr("empty folder with the Kalango/ subfolder").to_owned(),
        };
        let sl = widgets::wrapping(&sub, &["muted", "t11"]);
        widgets::line_height(&sl, 13);
        col.append(&sl);
        if c.kind == VaultKind::New {
            row.set_tooltip_text(Some(&first_use::display_path(&c.path, &self.home)));
        }
        row.append(&col);

        // the whole row is the target, not only the small circle
        let click = gtk::GestureClick::new();
        let r2 = radio.clone();
        click.connect_released(move |_, _, _, _| r2.set_active(true));
        row.add_controller(click);
        let w = Rc::downgrade(self);
        radio.connect_toggled(move |_| {
            if let Some(me) = w.upgrade() {
                me.sync_rows();
            }
        });
        self.choices.append(&row);
        self.rows.borrow_mut().push((c, radio.clone(), row));
        if selected {
            radio.set_active(true);
        }
        self.sync_rows();
    }

    fn sync_rows(&self) {
        for (_, radio, row) in self.rows.borrow().iter() {
            if radio.is_active() {
                row.add_css_class("on");
            } else {
                row.remove_css_class("on");
            }
        }
    }

    fn show_memory(&self, m: Option<MemoryInfo>) {
        widgets::clear(&self.memory_box);
        // the switch is one widget: take it out of an old row before it goes into a new one
        if let Some(p) = self.memory_switch.parent() {
            if let Some(b) = p.downcast_ref::<gtk::Box>() {
                b.remove(&self.memory_switch);
            }
        }
        match &m {
            Some(m) => {
                let row = hbox(10);
                row.set_widget_name("memory-row");
                row.append(&icon("database", 16, &["text2"]));
                let col = vbox(2);
                col.set_hexpand(true);
                let title = match m.count {
                    Some(n) => trf("{n} memories in memoria.json", &[("n", n.to_string())]),
                    None => trf("Current Memory in {file}", &[("file", m.file.to_owned())]),
                };
                let tl = widgets::wrapping(&title, &["t12", "medium"]);
                widgets::line_height(&tl, 15);
                col.append(&tl);
                let how = if m.encrypted {
                    tr("encrypted · key in the keyring")
                } else {
                    tr("plain text on disk")
                };
                let hl = widgets::wrapping(how, &["muted", "t11"]);
                widgets::line_height(&hl, 13);
                col.append(&hl);
                row.append(&col);
                row.append(&self.memory_switch);
                self.memory_box.append(&row);
                self.memory_box.append(&widgets::wrapping(
                    tr("They become “confirmed by you” (they were already yours). The Agents › Memory page will open this app."),
                    &["muted", "t11"],
                ));
            }
            None => {
                self.memory_box.append(&widgets::wrapping(
                    tr("No Memory found on this machine."),
                    &["muted", "t12"],
                ));
            }
        }
        *self.memory.borrow_mut() = m;
    }

    fn selected(&self) -> Option<VaultCandidate> {
        self.rows
            .borrow()
            .iter()
            .find(|(_, r, _)| r.is_active())
            .map(|(c, _, _)| c.clone())
    }

    fn pick_folder(self: &Rc<Self>) {
        // On KalangoOS this is the system's own chooser, not GTK's: the session sets GDK_DEBUG=portals and its portal
        // config sends FileChooser to kalango-shell (docs/TELAS.md §5.4)
        let dialog = gtk::FileDialog::new();
        dialog.set_title(tr("Choose another folder…"));
        let w = Rc::downgrade(self);
        dialog.select_folder(
            Some(&self.ctx.window),
            gtk::gio::Cancellable::NONE,
            move |r| {
                let (Some(me), Ok(file)) = (w.upgrade(), r) else {
                    return;
                };
                let Some(path) = file.path() else { return };
                let already = me.rows.borrow().iter().position(|(c, _, _)| c.path == path);
                if let Some(i) = already {
                    if let Some((_, radio, _)) = me.rows.borrow().get(i) {
                        radio.set_active(true);
                    }
                    return;
                }
                let group = Rc::new(RefCell::new(
                    me.rows.borrow().first().map(|(_, r, _)| r.clone()),
                ));
                me.add_choice(
                    VaultCandidate {
                        path,
                        kind: VaultKind::Chosen,
                        notes: 0,
                    },
                    true,
                    &group,
                );
            },
        );
    }

    /// "Começar": run the plan. The buttons wait; the answer comes back through [`FirstUse::on_applied`].
    fn begin(&self) {
        let Some(v) = self.selected() else { return };
        let memory = if self.memory_switch.is_active() {
            self.memory.borrow().clone()
        } else {
            None
        };
        let steps = first_use::plan(&v.path, memory.as_ref());
        self.busy.set(true);
        self.start.set_sensitive(false);
        self.later.set_sensitive(false);
        self.start.set_label(tr("Setting up…"));
        self.ctx.worker.send(Req::Apply { steps });
    }

    pub fn on_applied(&self, r: Result<Option<crate::service::SyncReport>, String>) {
        self.busy.set(false);
        self.start.set_sensitive(true);
        self.later.set_sensitive(true);
        self.start.set_label(tr("Start"));
        match r {
            // the import ran: say what it did, and open the vault page, which shows it as its last reading
            Ok(Some(report)) => {
                let i = &report.import;
                self.ctx.toast(
                    &first_use::ready_text(
                        i.added + i.changed + i.unchanged,
                        i.reviews,
                        i.quarantined,
                    ),
                    Tone::Ok,
                );
                self.ctx.go(Section::Vault);
            }
            Ok(None) => {
                self.ctx.toast(tr("The vault is ready."), Tone::Ok);
                self.ctx.go(Section::Explorer);
            }
            Err(e) => self.ctx.toast(
                &trf("Could not set up: {error}", &[("error", e)]),
                Tone::Error,
            ),
        }
        self.ctx.refresh();
    }
}

fn count_text(n: u32) -> String {
    // thousands grouped with a space, as the design writes them ("1 284")
    let digits = n.min(first_use::COUNT_CAP).to_string();
    let mut grouped = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            grouped.push(' ');
        }
        grouped.push(c);
    }
    if n >= first_use::COUNT_CAP {
        format!("{grouped}+")
    } else {
        grouped
    }
}
