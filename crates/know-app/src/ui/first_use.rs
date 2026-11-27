//! "Primeiro uso": choose the vault, bring the current Memory in, and let the engine set up. The folders are looked
//! at by the worker (never on the GTK thread); "Começar" sends the plan of [`crate::first_use`] and waits for the
//! answer. Measures: the design's page "39 · Kalango Mind · Primeiro uso" (wide column of 560 px, narrow fills).

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::prelude::*;

use super::clamp::Clamp;
use super::widgets::{self, button, hbox, icon, label, vbox, Kind};
use super::{Ctx, Layout, Section};
use crate::first_use::{self, MemoryInfo, Scan, VaultCandidate, VaultKind};
use crate::i18n::{tr, trf};
use crate::vm::Tone;
use crate::worker::Req;

pub struct FirstUse {
    pub root: gtk::Box,
    ctx: Rc<Ctx>,
    clamp: Clamp,
    bar_clamp: Clamp,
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

fn step(n: u32, title: &str) -> gtk::Box {
    let h = hbox(10);
    let badge = label(&n.to_string(), &["step-badge"]);
    badge.set_xalign(0.5);
    badge.set_halign(gtk::Align::Center);
    badge.set_valign(gtk::Align::Center);
    h.append(&badge);
    h.append(&label(title, &["t13", "semibold"]));
    h
}

fn card() -> gtk::Box {
    let c = vbox(10);
    c.add_css_class("card");
    c
}

impl FirstUse {
    pub fn new(ctx: Rc<Ctx>) -> Rc<FirstUse> {
        let home = std::env::var_os("HOME").map(std::path::PathBuf::from).unwrap_or_default();
        let root = vbox(0);
        root.set_hexpand(true);
        root.set_vexpand(true);
        root.set_widget_name("first-use");

        let page = vbox(14);
        page.set_margin_top(20);
        page.set_margin_bottom(12);
        page.set_margin_start(16);
        page.set_margin_end(16);
        let head = vbox(6);
        let logo = super::app_icon(36);
        logo.set_halign(gtk::Align::Start);
        head.append(&logo);
        head.append(&widgets::wrapping(tr("Welcome to Kalango Mind"), &["title22"]));
        head.append(&widgets::wrapping(
            tr("What your agents know, where it came from and why."),
            &["muted", "t13"],
        ));
        page.append(&head);

        // step 1: the vault
        let c1 = card();
        c1.set_widget_name("step-vault");
        c1.append(&step(1, tr("Choose the vault")));
        let choices = vbox(8);
        c1.append(&choices);
        let other = button(tr("Choose another folder…"), Kind::Flat);
        other.set_halign(gtk::Align::Start);
        other.set_widget_name("btn-other-folder");
        c1.append(&other);
        c1.append(&widgets::wrapping(
            tr("Your notes stay read-only. The engine writes only in Kalango/."),
            &["muted", "t11"],
        ));
        page.append(&c1);

        // step 2: the Memory
        let c2 = card();
        c2.set_widget_name("step-memory");
        c2.append(&step(2, tr("Bring in the current Memory")));
        let memory_box = vbox(8);
        c2.append(&memory_box);
        let memory_switch = gtk::Switch::new();
        memory_switch.set_valign(gtk::Align::Center);
        memory_switch.set_active(true);
        page.append(&c2);

        let scroller = gtk::ScrolledWindow::new();
        scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scroller.set_vexpand(true);
        scroller.set_hexpand(true);
        let clamp = Clamp::new(560, &page);
        clamp.set_hexpand(true);
        scroller.set_child(Some(&clamp));
        root.append(&scroller);

        // the buttons stay at the foot of the page, outside the scroll
        let bar = hbox(8);
        bar.set_margin_start(16);
        bar.set_margin_end(16);
        bar.set_margin_bottom(12);
        let start = button(tr("Start"), Kind::Primary);
        start.set_widget_name("btn-start");
        start.set_hexpand(true);
        let later = button(tr("Later"), Kind::Flat);
        later.set_widget_name("btn-later");
        bar.append(&start);
        bar.append(&later);
        let bar_clamp = Clamp::new(560, &bar);
        bar_clamp.set_hexpand(true);
        root.append(&bar_clamp);

        let me = Rc::new(FirstUse {
            root,
            ctx,
            clamp,
            bar_clamp,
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
            other.connect_clicked(move |_| {
                if let Some(me) = w.upgrade() {
                    me.pick_folder();
                }
            });
        }
        me.set_scanning();
        me
    }

    pub fn set_layout(&self, l: Layout) {
        let max = if l == Layout::Wide { 560 } else { 4000 };
        self.clamp.set_max(max);
        self.bar_clamp.set_max(max);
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
        self.choices.append(&label(tr("Looking for vaults…"), &["muted", "t12"]));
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

    fn add_choice(self: &Rc<Self>, c: VaultCandidate, selected: bool, group: &Rc<RefCell<Option<gtk::CheckButton>>>) {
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
        row.append(&icon(if c.kind == VaultKind::New { "plus" } else { "folder" }, 16, &["text2"]));
        let col = vbox(2);
        col.set_hexpand(true);
        let (title, class): (String, &[&str]) = if c.kind == VaultKind::New {
            (tr("Create a new vault").to_owned(), &["t12", "medium"])
        } else {
            (first_use::display_path(&c.path, &self.home), &["mono", "medium"])
        };
        col.append(&widgets::ellipsized(&title, class));
        let sub = match c.kind {
            VaultKind::Obsidian if c.notes > 0 => trf(
                "Obsidian detected · {n} notes · .obsidian/app.json",
                &[("n", count_text(c.notes))],
            ),
            VaultKind::Obsidian | VaultKind::Chosen => tr("Folder you chose").to_owned(),
            VaultKind::Markdown => trf("{n} Markdown notes", &[("n", count_text(c.notes))]),
            VaultKind::New => tr("empty folder with the Kalango/ subfolder").to_owned(),
        };
        col.append(&widgets::wrapping(&sub, &["muted", "t11"]));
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
                col.append(&widgets::wrapping(&title, &["t12", "medium"]));
                let how = if m.encrypted {
                    tr("encrypted · key in the keyring")
                } else {
                    tr("plain text on disk")
                };
                col.append(&widgets::wrapping(how, &["muted", "t11"]));
                row.append(&col);
                row.append(&self.memory_switch);
                self.memory_box.append(&row);
                self.memory_box.append(&widgets::wrapping(
                    tr("They become “confirmed by you” (they were already yours). The Agents › Memory page will open this app."),
                    &["muted", "t11"],
                ));
            }
            None => {
                self.memory_box
                    .append(&widgets::wrapping(tr("No Memory found on this machine."), &["muted", "t12"]));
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
        let dialog = gtk::FileDialog::new();
        dialog.set_title(tr("Choose another folder…"));
        let w = Rc::downgrade(self);
        dialog.select_folder(Some(&self.ctx.window), gtk::gio::Cancellable::NONE, move |r| {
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
            let group = Rc::new(RefCell::new(me.rows.borrow().first().map(|(_, r, _)| r.clone())));
            me.add_choice(
                VaultCandidate { path, kind: VaultKind::Chosen, notes: 0 },
                true,
                &group,
            );
        });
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

    pub fn on_applied(&self, r: Result<(), String>) {
        self.busy.set(false);
        self.start.set_sensitive(true);
        self.later.set_sensitive(true);
        self.start.set_label(tr("Start"));
        match r {
            Ok(()) => {
                self.ctx.toast(tr("The vault is ready."), Tone::Ok);
                self.ctx.go(Section::Explorer);
            }
            Err(e) => self.ctx.toast(&trf("Could not set up: {error}", &[("error", e)]), Tone::Error),
        }
        self.ctx.refresh();
    }
}

fn count_text(n: u32) -> String {
    if n >= first_use::COUNT_CAP {
        format!("{n}+")
    } else {
        n.to_string()
    }
}
