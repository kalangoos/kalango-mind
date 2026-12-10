//! "Fila de revisão" (docs/TELAS.md §3.1 item 4; design "Mind · Fila de revisão"): the pending items on the left with
//! the design's tabs, the chosen item in the middle (the source first, the text that goes to memory, where it lands),
//! the decisions at the foot, and the quarantine and the batch on the right.
//!
//! Real today: the list (`reviews`), each item whole (`review`), "Aprovar na memória" with the one-time key
//! (`confirmar`, through `confirm.rs`), "Pedir nova chave" (`reissue`) and "Rejeitar" (`reject`). Editing, keeping as
//! a hypothesis and batches wait for the service (R3 of docs/TELAS-PEDIDOS-SERVICO.md) and say so.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::prelude::*;

use super::approve::{decision_bar, Act, Approve};
use super::extra::{self, Page};
use super::forget::banner;
use super::kit;
use super::parts;
use super::widgets::{self, button, hbox, icon, label, line_height, vbox, Kind as Btn};
use super::{Ctx, Layout, Section};
use crate::api::ApiError;
use crate::i18n::{tr, trf};
use crate::queue::{self, HeldPage, QueuePage, ReviewDetail, ReviewRow, Tab};
use crate::vm::{EngineState, Tone};

pub const KEY: &str = "review";

pub const CSS: &str = r#"
.rv-row { padding: 9px 10px; border-radius: 6px; }
window.mind button.flat.rv-row.sel { background: @k_raised; }
window.mind button.flat.rv-held-banner { border: 1px solid alpha(@k_coral, 0.7); border-radius: 6px; padding: 8px 10px; }
.rv-check { border: 1px solid @k_border; border-radius: 3px; min-width: 12px; min-height: 12px; }
.rv-row .rv-lock { color: @k_coral; }
button.rv-tab { padding: 4px 8px; border-radius: 4px; font-size: 12px; color: @k_muted; min-height: 0; background: none; border: none; }
button.rv-tab.on { background: @k_surface2; color: @k_text; font-weight: 600; }
.rv-field { background: @k_bg; border: 1px solid @k_border; border-radius: 4px; padding: 9px 12px; }
.rv-held { border: 1px solid alpha(@k_coral, 0.55); border-radius: 6px; padding: 10px; }
.rv-held .rv-held-title { color: @k_coral; font-weight: 600; font-size: 12px; }
.rv-excerpt { background: @k_bg; border: 1px solid alpha(@k_coral, 0.55); border-radius: 4px; padding: 6px 8px; }
"#;

enum Detail {
    None,
    Loading,
    Loaded(Box<ReviewDetail>),
    Failed(String),
}

pub struct ReviewPage {
    me: std::rc::Weak<ReviewPage>,
    root: gtk::Box,
    ctx: Rc<Ctx>,
    columns: gtk::Box,
    left: gtk::Box,
    mid: gtk::Box,
    side: gtk::Box,
    /// Narrow: "N na quarentena · nunca vão a agentes ›" over the list (the side column is hidden).
    held_banner: gtk::Button,
    layout: Cell<Layout>,
    /// Narrow: the chosen item fills the page (the list comes back with "‹ Fila").
    focused: Cell<bool>,
    count: gtk::Label,
    tabs: gtk::Box,
    list: gtk::Box,
    more: gtk::Button,
    center: gtk::Box,
    held_box: gtk::Box,
    held_count: gtk::Label,
    approve: Rc<Approve>,
    reject: Rc<Act>,
    tab: Cell<Tab>,
    page: RefCell<Option<Result<QueuePage, ApiError>>>,
    held: RefCell<Option<HeldPage>>,
    selected: RefCell<Option<String>>,
    detail: RefCell<Detail>,
    state: RefCell<EngineState>,
    gen_list: Cell<u64>,
    gen_detail: Cell<u64>,
    gen_held: Cell<u64>,
    generation: Cell<u64>,
}

impl ReviewPage {
    pub fn build(ctx: Rc<Ctx>) -> Rc<dyn Page> {
        let root = vbox(0);
        root.set_hexpand(true);
        root.set_vexpand(true);
        root.set_widget_name(KEY);
        let columns = hbox(10);
        columns.set_hexpand(true);
        columns.set_vexpand(true);

        // left: the queue
        let left = vbox(0);
        left.add_css_class("xcard");
        left.set_widget_name("review-list");
        left.set_hexpand(false);
        let head = hbox(8);
        let t = label(tr("Review queue"), &["sh-panel-title"]);
        line_height(&t, 18);
        head.append(&t);
        let count = label("—", &["sh-count", "warn", "tnum"]);
        count.set_widget_name("review-count");
        count.set_valign(gtk::Align::Center);
        head.append(&count);
        head.append(&widgets::spacer());
        head.append(&label(tr("oldest first"), &["xnote"]));
        left.append(&head);
        let held_banner = gtk::Button::new();
        held_banner.add_css_class("flat");
        held_banner.add_css_class("rv-held-banner");
        held_banner.set_widget_name("btn-held-banner");
        held_banner.set_margin_top(10);
        held_banner.set_visible(false);
        {
            let c = ctx.clone();
            held_banner.connect_clicked(move |_| c.go(Section::Quarantine));
        }
        left.append(&held_banner);
        let tabs = hbox(2);
        tabs.set_margin_top(12);
        tabs.set_widget_name("review-tabs");
        left.append(&tabs);
        let list = vbox(2);
        list.set_widget_name("review-rows");
        let more = button(tr("Show more"), Btn::Flat);
        more.set_widget_name("btn-more");
        more.set_visible(false);
        let lcol = vbox(6);
        lcol.append(&list);
        lcol.append(&more);
        let scroll = gtk::ScrolledWindow::new();
        scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scroll.set_vexpand(true);
        scroll.set_margin_top(10);
        scroll.set_child(Some(&lcol));
        left.append(&scroll);
        let foot = hbox(8);
        foot.set_margin_top(10);
        let fi = icon("filter", 12, &["muted-fg"]);
        foot.append(&fi);
        let ft = widgets::ellipsized(tr("Batch only with a filter and a sample"), &["xnote"]);
        ft.set_hexpand(true);
        foot.append(&ft);
        let batch = button(tr("Approve in batch…"), Btn::Secondary);
        batch.set_sensitive(false);
        batch.set_tooltip_text(Some(tr(
            "Not available yet: the service does not approve in batch.",
        )));
        foot.append(&batch);
        left.append(&foot);
        // the reason is written, not only in a tooltip (the side column with the batch card hides at 480 px)
        let fr = widgets::wrapping(
            tr("Not available yet: the service does not approve in batch."),
            &["xnote"],
        );
        fr.set_margin_top(4);
        left.append(&fr);

        // middle: the chosen item
        let center = vbox(12);
        center.set_widget_name("review-detail");
        center.set_hexpand(true);
        center.set_margin_start(8);
        center.set_margin_end(8);
        center.set_margin_top(8);
        let main_scroll = gtk::ScrolledWindow::new();
        main_scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        main_scroll.set_hexpand(true);
        main_scroll.set_vexpand(true);
        main_scroll.set_child(Some(&center));
        let approve = Approve::new(ctx.clone(), "review-approve", tr("Approve into memory"));
        let reject = Act::new(
            ctx.clone(),
            "review-reject",
            tr("Reject"),
            tr("Reject for good?"),
            Btn::Danger,
            queue::reject,
        );
        reject.button.set_widget_name("btn-reject");
        let edit = button(tr("Edit and approve"), Btn::Secondary);
        edit.set_sensitive(false);
        edit.set_tooltip_text(Some(tr(
            "Not available yet: the service does not take an edited text.",
        )));
        let keep = button(tr("Keep as hypothesis"), Btn::Secondary);
        keep.set_sensitive(false);
        keep.set_tooltip_text(Some(tr(
            "Not available yet: the service has no “keep as hypothesis”.",
        )));
        let bar = decision_bar(
            &[&approve.button, &edit, &keep, &reject.button],
            tr("Rejecting retracts the item: it leaves what holds today and stays only in the history."),
        );
        bar.append(&widgets::wrapping(
            tr("“Edit and approve” and “Keep as hypothesis” are not available yet: the service does not take them."),
            &["xnote"],
        ));
        bar.append(&approve.status);
        let mid = vbox(10);
        mid.set_hexpand(true);
        let back = button(tr("‹ Queue"), Btn::Flat);
        back.set_widget_name("btn-back-to-queue");
        back.set_halign(gtk::Align::Start);
        back.set_visible(false);
        mid.append(&back);
        mid.append(&main_scroll);
        mid.append(&bar);

        // right: quarantine and batch
        let side = vbox(10);
        side.set_valign(gtk::Align::Start);
        side.set_hexpand(false);
        let held_count = label("—", &["sh-count", "tnum"]);
        let open = gtk::Button::with_label(tr("open"));
        open.add_css_class("link");
        open.set_widget_name("btn-open-quarantine");
        {
            let c = ctx.clone();
            open.connect_clicked(move |_| c.go(Section::Quarantine));
        }
        let qhead = hbox(6);
        qhead.append(&held_count);
        qhead.append(&open);
        let (qc, qb) =
            kit::section_card_with("review-quarantine", tr("Quarantine"), Some(qhead.upcast()));
        qb.append(&widgets::wrapping(
            tr("Text that gives orders or imitates the system is held here before being indexed. It never goes to an agent; no approval removes the taint."),
            &["xnote"],
        ));
        let held_box = vbox(8);
        qb.append(&held_box);
        side.append(&qc);
        let (bc, bb) = kit::section_card(
            "review-batch",
            tr("Approve in batch"),
            Some(kit::soon_chip(tr(
                "The service does not approve in batch yet",
            ))),
        );
        bb.append(&widgets::wrapping(
            tr("Only with an explicit filter and a sample you check first."),
            &["xnote"],
        ));
        let sample = button(tr("Check the sample"), Btn::Secondary);
        sample.set_sensitive(false);
        sample.set_tooltip_text(Some(tr(
            "Not available yet: the service does not approve in batch.",
        )));
        bb.append(&sample);
        let lock = hbox(6);
        let li = icon("lock", 10, &["error-fg"]);
        li.set_valign(gtk::Align::Start);
        lock.append(&li);
        lock.append(&widgets::wrapping(
            tr("Outside any batch: items with taint, sensitive items and kinds that steer agents (rule, preference, procedure, lesson)."),
            &["xnote"],
        ));
        bb.append(&lock);
        side.append(&bc);

        columns.append(&left);
        columns.append(&mid);
        columns.append(&side);
        root.append(&columns);

        let page = Rc::new_cyclic(|me| ReviewPage {
            me: me.clone(),
            root,
            ctx,
            columns,
            left,
            mid,
            side,
            held_banner,
            layout: Cell::new(Layout::Wide),
            focused: Cell::new(false),
            count,
            tabs,
            list,
            more,
            center,
            held_box,
            held_count,
            approve,
            reject,
            tab: Cell::new(Tab::All),
            page: RefCell::new(None),
            held: RefCell::new(None),
            selected: RefCell::new(None),
            detail: RefCell::new(Detail::None),
            state: RefCell::new(EngineState::Starting),
            gen_list: Cell::new(0),
            gen_detail: Cell::new(0),
            gen_held: Cell::new(0),
            generation: Cell::new(0),
        });
        let w = Rc::downgrade(&page);
        back.connect_clicked(move |_| {
            if let Some(p) = w.upgrade() {
                p.focused.set(false);
                p.arrange();
            }
        });
        let w = Rc::downgrade(&page);
        page.approve.on_confirmed(move |review, _| {
            if let Some(p) = w.upgrade() {
                // the approval itself says "Confirmado por você" (one toast)
                p.after_decision(review, None);
            }
        });
        let w = Rc::downgrade(&page);
        page.reject.on_done(move |review, r| {
            if let Some(p) = w.upgrade() {
                match r {
                    Ok(()) => {
                        p.after_decision(review, Some(tr("Rejected: nothing was confirmed.")))
                    }
                    Err(e) => p.ctx.toast(&crate::explore::error_text(&e), Tone::Error),
                }
            }
        });
        let w = Rc::downgrade(&page);
        page.more.connect_clicked(move |_| {
            if let Some(p) = w.upgrade() {
                p.load_more();
            }
        });
        page.render_list();
        page.render_detail();
        page
    }

    fn next(&self) -> u64 {
        let g = self.generation.get() + 1;
        self.generation.set(g);
        g
    }

    fn refresh(&self) {
        let g = self.next();
        self.gen_list.set(g);
        extra::submit(&self.ctx, KEY, g, |sock| queue::pending(sock, 0));
        let g = self.next();
        self.gen_held.set(g);
        extra::submit(&self.ctx, KEY, g, queue::quarantine);
    }

    fn load_more(&self) {
        let offset = match &*self.page.borrow() {
            Some(Ok(p)) => p.rows.len(),
            _ => return,
        };
        let g = self.next();
        self.gen_list.set(g);
        self.more.set_sensitive(false);
        extra::submit(&self.ctx, KEY, g, move |sock| queue::pending(sock, offset));
    }

    /// Wide: the three columns. Narrow: the list, or the chosen item with "‹ Fila" (the design's 480 px screen).
    fn arrange(&self) {
        let wide = self.layout.get() == Layout::Wide;
        let focused = !wide && self.focused.get();
        self.left.set_visible(wide || !focused);
        self.mid.set_visible(wide || focused);
        self.side.set_visible(wide);
        self.held_banner
            .set_visible(!wide && self.held.borrow().as_ref().is_some_and(|h| h.total > 0));
        if let Some(b) = self.mid.first_child() {
            b.set_visible(focused);
        }
    }

    /// Keeps the chosen item when the tab still shows it; otherwise the tab's first item, or nothing (an empty tab
    /// never shows an item of another tab).
    fn fit_selection(self: &Rc<Self>) {
        let rows = self.visible_rows();
        let sel = self.selected.borrow().clone();
        if sel.is_some_and(|s| rows.iter().any(|r| r.item.id == s)) {
            self.render_list();
            return;
        }
        match rows.first() {
            Some(r) => {
                let id = r.item.id.clone();
                self.select(&id);
            }
            None => {
                *self.selected.borrow_mut() = None;
                *self.detail.borrow_mut() = Detail::None;
                self.render_list();
                self.render_detail();
            }
        }
    }

    fn select(self: &Rc<Self>, id: &str) {
        *self.selected.borrow_mut() = Some(id.to_owned());
        *self.detail.borrow_mut() = Detail::Loading;
        // never bound to the previous item while this one loads
        self.approve.set_review(None, Err(String::new()));
        self.reject.set_target(None, Err(String::new()));
        let g = self.next();
        self.gen_detail.set(g);
        let id = id.to_owned();
        extra::submit(&self.ctx, KEY, g, move |sock| queue::review(sock, &id));
        self.render_list();
        self.render_detail();
    }

    /// After a decision on `decided`: it leaves the list and the counts are asked again. When the person is still
    /// on it, the next one is chosen; when they moved on meanwhile, their choice stays.
    fn after_decision(self: &Rc<Self>, decided: &str, text: Option<&str>) {
        if let Some(t) = text {
            self.ctx.toast(t, Tone::Ok);
        }
        if self.selected.borrow().as_deref() == Some(decided) {
            self.focused.set(false);
            self.arrange();
            *self.selected.borrow_mut() = None;
            *self.detail.borrow_mut() = Detail::None;
        }
        self.refresh();
        self.ctx.refresh();
    }

    fn visible_rows(&self) -> Vec<ReviewRow> {
        match &*self.page.borrow() {
            Some(Ok(p)) => p
                .rows
                .iter()
                .filter(|r| self.tab.get().holds(&r.item.kind))
                .cloned()
                .collect(),
            _ => Vec::new(),
        }
    }

    fn render_tabs(self: &Rc<Self>) {
        widgets::clear(&self.tabs);
        let page = self.page.borrow();
        let rows: &[ReviewRow] = match &*page {
            Some(Ok(p)) => &p.rows,
            _ => &[],
        };
        // a kind's count is known only when the whole queue is loaded (the service counts only the total)
        let complete = matches!(&*page, Some(Ok(p)) if p.rows.len() as u64 >= p.total);
        for t in Tab::ALL {
            let text = if t == Tab::All {
                let n = match &*page {
                    Some(Ok(p)) => p.total as usize,
                    _ => 0,
                };
                format!("{} {n}", t.label())
            } else if complete {
                format!("{} {}", t.label(), queue::tab_count(rows, t))
            } else {
                t.label().to_owned()
            };
            let b = gtk::Button::with_label(&text);
            b.add_css_class("rv-tab");
            b.set_widget_name(&format!("tab-{}", t.key()));
            if t == self.tab.get() {
                b.add_css_class("on");
            }
            let w = Rc::downgrade(self);
            b.connect_clicked(move |_| {
                if let Some(p) = w.upgrade() {
                    p.tab.set(t);
                    p.fit_selection();
                }
            });
            self.tabs.append(&b);
        }
    }

    fn render_list(self: &Rc<Self>) {
        self.render_tabs();
        widgets::clear(&self.list);
        let state = self.state.borrow().clone();
        let page_total = match &*self.page.borrow() {
            Some(Ok(p)) => Some((p.total, p.rows.len())),
            _ => None,
        };
        self.count.set_text(
            &page_total.map_or_else(|| "—".to_owned(), |(t, _)| crate::vault_view::group(t)),
        );
        match &*self.page.borrow() {
            None if !state.is_ready() => {
                self.list.append(&kit::empty_block(
                    "review-off",
                    "info",
                    tr("The engine is not answering"),
                    tr("The queue appears when the engine is running."),
                ));
            }
            None => {
                let (sk, _) = widgets::skeleton(3);
                self.list.append(&sk);
            }
            Some(Err(e)) => {
                self.list.append(&kit::empty_block(
                    "review-error",
                    "alert",
                    tr("The queue could not be read"),
                    &crate::explore::error_text(e),
                ));
            }
            Some(Ok(_)) => {}
        }
        let rows = self.visible_rows();
        if matches!(&*self.page.borrow(), Some(Ok(_))) && rows.is_empty() {
            let (t, x) = if self.tab.get() == Tab::All {
                (tr("Nothing waits for you"), tr("What the agents propose and what the vault needs you to decide appears here."))
            } else {
                (
                    tr("Nothing in this tab"),
                    tr("The other tabs may have items."),
                )
            };
            self.list
                .append(&kit::empty_block("review-empty", "check", t, x));
        }
        let selected = self.selected.borrow().clone();
        for (i, r) in rows.iter().enumerate() {
            self.list
                .append(&self.row(i, r, selected.as_deref() == Some(r.item.id.as_str())));
        }
        self.more.set_sensitive(true);
        self.more
            .set_visible(page_total.is_some_and(|(t, n)| t as usize > n));
    }

    fn row(self: &Rc<Self>, i: usize, r: &ReviewRow, on: bool) -> gtk::Button {
        let b = gtk::Button::new();
        b.add_css_class("flat");
        b.add_css_class("rv-row");
        if on {
            b.add_css_class("sel");
        }
        b.set_widget_name(&format!("review-row-{i}"));
        let row = hbox(10);
        // the batch selection box (the batch waits for R3), or the lock of what never goes in a batch
        let mark: gtk::Widget = if r.item.taint.is_empty() {
            let b = hbox(0);
            b.add_css_class("rv-check");
            b.set_sensitive(false);
            b.upcast()
        } else {
            icon("lock", 12, &["rv-lock"]).upcast()
        };
        mark.set_valign(gtk::Align::Start);
        mark.set_margin_top(2);
        row.append(&mark);
        let col = vbox(5);
        col.set_hexpand(true);
        let title = widgets::wrapping(&queue::row_title(r), &["t12", "medium"]);
        title.set_max_width_chars(1);
        line_height(&title, 16);
        col.append(&title);
        let meta = hbox(6);
        meta.append(&widgets::chip(&queue::kind_chip(&r.item.kind)));
        meta.append(&widgets::ellipsized(
            &queue::row_origin(&r.item),
            &["xnote"],
        ));
        if let Some(a) = &r.fact {
            let (_, n) = crate::explore::shown_confidence(&a.status, a.confidence);
            if n != "—" {
                meta.append(&label(&n, &["tnum", "t11", "warn-fg"]));
            }
        }
        col.append(&meta);
        if !r.item.taint.is_empty() {
            let t = hbox(6);
            for k in &r.item.taint {
                let mut c = crate::vm::Chip::new(k.clone(), Tone::Error);
                c.icon = Some("alert");
                t.append(&widgets::chip(&c));
            }
            t.append(&label(tr("never in a batch"), &["t11", "error-fg"]));
            col.append(&t);
        }
        row.append(&col);
        b.set_child(Some(&row));
        let id = r.item.id.clone();
        let w = Rc::downgrade(self);
        b.connect_clicked(move |_| {
            if let Some(p) = w.upgrade() {
                // narrow: a click (not the automatic first choice) opens the item over the list
                if p.layout.get() == Layout::Narrow {
                    p.focused.set(true);
                    p.arrange();
                }
                p.select(&id);
            }
        });
        b
    }

    fn render_detail(self: &Rc<Self>) {
        widgets::clear(&self.center);
        let d = self.detail.borrow();
        match &*d {
            Detail::None => {
                self.approve.set_review(None, Err(String::new()));
                self.reject.set_target(None, Err(String::new()));
                self.center.append(&kit::empty_block(
                    "review-detail-empty",
                    "info",
                    tr("No item selected"),
                    tr("Pick an item on the left: its source comes first, then the text that goes to memory and where it lands if you approve."),
                ));
            }
            Detail::Loading => {
                self.approve.set_review(None, Err(String::new()));
                self.reject.set_target(None, Err(String::new()));
                let (sk, _) = widgets::skeleton(4);
                self.center.append(&sk);
            }
            Detail::Failed(m) => {
                self.approve.set_review(None, Err(String::new()));
                self.reject.set_target(None, Err(String::new()));
                self.center.append(&banner(
                    Tone::Error,
                    "alert",
                    tr("Could not open this item"),
                    m,
                ));
            }
            Detail::Loaded(d) => self.build_detail(d),
        }
    }

    fn build_detail(self: &Rc<Self>, d: &ReviewDetail) {
        let decide = queue::decisions(&d.item);
        self.approve
            .set_review(Some(&d.item.id), decide.approve.clone());
        self.reject
            .set_target(Some(&d.item.id), decide.reject.clone());

        let top = hbox(8);
        let chips = parts::chips_line(&queue::detail_chips(d));
        chips.set_hexpand(true);
        top.append(&chips);
        let when = trf(
            "arrived on {date} · {reason}",
            &[
                ("date", crate::dates::short(&d.item.created_at)),
                ("reason", queue::reason_text(&d.item.reason)),
            ],
        );
        let wl = widgets::ellipsized(&when, &["xnote"]);
        wl.set_xalign(1.0);
        top.append(&wl);
        self.center.append(&top);
        let title = widgets::wrapping(
            &queue::row_title(&ReviewRow {
                item: d.item.clone(),
                fact: d.fact.clone(),
            }),
            &["title22"],
        );
        title.set_widget_name("review-title");
        title.set_selectable(true);
        self.center.append(&title);
        if let Some(n) = queue::note_name(&d.item.reference) {
            self.center.append(&label(
                &trf("note {name}", &[("name", n)]),
                &["t12", "muted"],
            ));
        }

        // the source first
        let head = hbox(8);
        head.append(&kit::caps(tr("Where it came from (the source first)")));
        head.append(&widgets::spacer());
        let evidence = d.fact.as_ref().map_or(0, |a| a.evidence_detail.len());
        // no count when there is none: the card below says where the request came from
        if evidence > 0 {
            head.append(&label(
                &trf("evidence: {n}", &[("n", evidence.to_string())]),
                &["xnote"],
            ));
        }
        self.center.append(&head);
        let sources = widgets::flow(300, 10);
        match &d.fact {
            Some(a) if !a.evidence_detail.is_empty() => {
                for (i, e) in a.evidence_detail.iter().enumerate() {
                    widgets::flow_add(&sources, &parts::evidence_detail_card(i, e), 300);
                }
            }
            _ => {
                widgets::flow_add(&sources, &origin_card(d), 300);
            }
        }
        self.center.append(&sources);

        // a review about the vault (a link, a copy, a merge mark...) has no text that goes to memory: the person
        // opens the note and decides there, or rejects it here
        if d.fact.is_none() {
            let (vc, vb) = kit::section_card("review-vault", tr("What to decide"), None);
            vb.append(&widgets::wrapping(
                &trf(
                    "The vault asks you about this note: {reason}. Nothing goes to memory from here.",
                    &[("reason", queue::reason_text(&d.item.reason))],
                ),
                &["t12"],
            ));
            // `doc:<path in the vault>`: the path is what the Explorer opens
            let reference = d
                .item
                .reference
                .strip_prefix("doc:")
                .unwrap_or(&d.item.reference);
            if !reference.is_empty() {
                vb.append(&parts::kv(tr("Note"), reference));
                let open = button(tr("Open in the Explorer"), Btn::Secondary);
                open.set_widget_name("btn-open-reference");
                open.set_halign(gtk::Align::Start);
                let c = self.ctx.clone();
                let r = reference.to_owned();
                open.connect_clicked(move |_| {
                    c.go(Section::Explorer);
                    c.open_detail(&r);
                });
                vb.append(&open);
            }
            self.center.append(&vc);
        }

        // the text that goes to memory
        let (tc, tb) = kit::section_card(
            "review-text",
            tr("Text that goes to memory"),
            Some(kit::soon_chip(tr("Editing waits for the service"))),
        );
        let text = d
            .fact
            .as_ref()
            .map_or_else(|| queue::reason_text(&d.item.reason), |a| a.text.clone());
        tb.append(&field(tr("Text"), &text));
        let two = widgets::flow(220, 10);
        let scope = d
            .fact
            .as_ref()
            .and_then(|a| a.scope.clone())
            .unwrap_or_else(|| "—".to_owned());
        let sens = d
            .fact
            .as_ref()
            .and_then(|a| a.sensitivity.clone())
            .unwrap_or_else(|| "—".to_owned());
        widgets::flow_add(&two, &field(tr("Scope"), &scope), 220);
        widgets::flow_add(&two, &field(tr("Sensitivity"), &sens), 220);
        tb.append(&two);
        if d.fact.is_some() {
            self.center.append(&tc);
        }

        if decide.approve.is_ok() {
            let b = banner(
                Tone::Info,
                "info",
                tr("Where it lands if you approve"),
                &queue::lands_text(d),
            );
            b.set_widget_name("review-lands");
            self.center.append(&b);
        } else if let Err(why) = &decide.approve {
            let tone = if d.item.taint.is_empty() {
                Tone::Warn
            } else {
                Tone::Error
            };
            let b = banner(tone, "alert", tr("Not approved with a key"), why);
            b.set_widget_name("review-why-not");
            self.center.append(&b);
        }
        self.ctx.anims.fade_in(&self.center);
    }

    fn render_held(self: &Rc<Self>) {
        widgets::clear(&self.held_box);
        let held = self.held.borrow();
        self.held_count.set_text(
            &held
                .as_ref()
                .map_or_else(|| "—".to_owned(), |h| crate::vault_view::group(h.total)),
        );
        let Some(h) = &*held else { return };
        self.held_banner.set_child(Some(&{
            let b = hbox(8);
            b.append(&icon("shield", 12, &["error-fg"]));
            let t = widgets::ellipsized(
                &trf(
                    "{n} in the quarantine · never go to agents",
                    &[("n", h.total.to_string())],
                ),
                &["t12"],
            );
            t.set_hexpand(true);
            b.append(&t);
            b.append(&label("›", &["muted"]));
            b
        }));
        self.held_banner
            .set_visible(self.layout.get() == Layout::Narrow && h.total > 0);
        for item in h.items.iter().take(2) {
            let c = vbox(6);
            c.add_css_class("rv-held");
            let t = hbox(6);
            t.append(&icon("shield", 12, &["error-fg"]));
            t.append(&widgets::ellipsized(
                &queue::held_title(&item.reason),
                &["rv-held-title"],
            ));
            t.append(&label(
                &crate::dates::short(&item.created_at),
                &["xnote", "tnum"],
            ));
            c.append(&t);
            let ex = widgets::ellipsized(&crate::explore::shown(&item.excerpt), &["xmono", "t11"]);
            let exb = hbox(0);
            exb.add_css_class("rv-excerpt");
            exb.append(&ex);
            c.append(&exb);
            c.append(&widgets::ellipsized(
                &queue::held_source(item).0,
                &["xnote"],
            ));
            self.held_box.append(&c);
        }
    }
}

/// A read-only field of the design's form: its label and the value in a dark box.
fn field(title: &str, value: &str) -> gtk::Box {
    let b = vbox(6);
    b.set_hexpand(true);
    b.append(&label(title, &["xsub"]));
    let f = hbox(0);
    f.add_css_class("rv-field");
    let v = widgets::wrapping(value, &["t12"]);
    v.set_selectable(true);
    f.append(&v);
    b.append(&f);
    b
}

/// When the item has no evidence of its own: where the request came from (typed, pasted, a note of the vault).
fn origin_card(d: &ReviewDetail) -> gtk::Box {
    let card = vbox(8);
    card.add_css_class("card");
    card.set_widget_name("review-origin");
    let head = hbox(8);
    let (ic, title, tone) = match d.item.reason.as_str() {
        "lembrar" => ("check", tr("You typed this request"), Tone::Ok),
        "colado" => ("alert", tr("Text pasted from elsewhere"), Tone::Error),
        _ => ("doc", tr("A note of the vault"), Tone::Neutral),
    };
    head.append(&icon(
        ic,
        13,
        &[match tone {
            Tone::Ok => "ok-fg",
            Tone::Error => "error-fg",
            _ => "text2",
        }],
    ));
    head.append(&widgets::ellipsized(title, &["card-title"]));
    card.append(&head);
    card.append(&widgets::wrapping(
        &queue::reason_text(&d.item.reason),
        &["t12"],
    ));
    for (k, v) in queue::detail_fields(&d.detail) {
        card.append(&parts::kv(&k, &v));
    }
    card.append(&label(
        &crate::dates::short(&d.item.created_at),
        &["xnote", "tnum"],
    ));
    card
}

impl Page for ReviewPage {
    fn root(&self) -> gtk::Widget {
        self.root.clone().upcast()
    }

    fn show(&self) {
        self.ctx.anims.fade_in(&self.root);
        if self.state.borrow().is_ready() {
            self.refresh();
        }
    }

    fn set_layout(&self, l: Layout) {
        self.layout.set(l);
        let wide = l == Layout::Wide;
        self.columns.set_orientation(if wide {
            gtk::Orientation::Horizontal
        } else {
            gtk::Orientation::Vertical
        });
        self.left.set_size_request(if wide { 420 } else { -1 }, -1);
        self.left.set_vexpand(true);
        self.side.set_size_request(if wide { 330 } else { -1 }, -1);
        self.arrange();
    }

    fn set_state(&self, s: &EngineState) {
        let was = self.state.replace(s.clone()).is_ready();
        if s.is_ready() && !was {
            self.refresh();
        }
    }

    fn on_answer(&self, generation: u64, payload: Box<dyn Any + Send>) {
        // `Page` hands `&self`; the rows' handlers need the `Rc`
        let Some(me) = self.me.upgrade() else { return };
        let payload = match extra::take_or::<QueuePage>(payload) {
            Ok(r) => {
                if generation == self.gen_list.get() {
                    let r = r.map(|mut p| {
                        // a "show more" page appends to what is listed
                        if p.offset > 0 {
                            if let Some(Ok(old)) = &*self.page.borrow() {
                                let mut rows = old.rows.clone();
                                rows.append(&mut p.rows);
                                p.rows = rows;
                            }
                        }
                        p
                    });
                    *self.page.borrow_mut() = Some(r);
                    me.fit_selection();
                }
                return;
            }
            Err(p) => p,
        };
        let payload = match extra::take_or::<ReviewDetail>(payload) {
            Ok(r) => {
                if generation == self.gen_detail.get() {
                    *self.detail.borrow_mut() = match r {
                        Ok(d) => Detail::Loaded(Box::new(d)),
                        Err(e) => Detail::Failed(crate::explore::error_text(&e)),
                    };
                    me.render_detail();
                }
                return;
            }
            Err(p) => p,
        };
        if let Ok(r) = extra::take_or::<HeldPage>(payload) {
            if generation == self.gen_held.get() {
                *self.held.borrow_mut() = r.ok();
                me.render_held();
            }
        }
    }
}
