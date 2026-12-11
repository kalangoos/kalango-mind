//! "Fila de revisão" (docs/TELAS.md §3.1 item 4; design "Mind · Fila de revisão"): the pending items on the left with
//! the design's tabs, the chosen item in the middle (the source first, the text that goes to memory, where it lands),
//! the decisions at the foot, and the quarantine and the batch on the right. With less width the quarantine and the
//! batch go under the item and the list narrows (`ReviewPage::place`); at 480 px the list or the item fills the page.
//!
//! Each tab is the service's own list of its kinds (`reviews --kind K`, one call per kind, merged oldest first and
//! paged by a cursor per kind) and its count is the service's total (`--limit 0`, one light call per kind); at 480 px
//! the tabs are the "Tudo ▾" menu.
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
use crate::queue::{self, HeldPage, QueuePage, ReviewDetail, ReviewRow, Tab, TabCounts};
use crate::vm::{EngineState, Tone};

pub const KEY: &str = "review";

pub const CSS: &str = r#"
.rv-list-card { background: @k_surface; border: 1px solid @k_border; border-radius: 8px; }
.rv-row { padding: 9px 10px; border-radius: 6px; }
window.mind button.flat.rv-row.sel { background: @k_raised; }
window.mind box button.flat.rv-held-banner { background: @k_surface; border: 1px solid alpha(@k_coral, 0.7); border-radius: 6px; padding: 8px 10px; min-height: 0; }
.rv-check { background: @k_field; border: 1px solid @k_border; border-radius: 4px; min-width: 14px; min-height: 14px; }
.rv-row .rv-lock { color: @k_coral; }
button.rv-tab { padding: 0 10px; min-height: 28px; border-radius: 4px; font-size: 12px; color: @k_muted; background: none; border: none; box-shadow: none; }
button.rv-tab:hover { background: alpha(@k_raised, 0.5); }
button.rv-tab.on { background: @k_raised; color: @k_text; font-weight: 600; }
button.rv-tab.tight { padding: 0 6px; }
menubutton.rv-filter > button { min-height: 28px; padding: 0 8px 0 10px; border-radius: 4px; background: @k_control; border: none; box-shadow: none; color: @k_muted; font-size: 12px; }
menubutton.rv-filter > button:hover, menubutton.rv-filter > button:checked { background: @k_raised; }
window.mind popover button.flat.menuitem.rv-filter-item { min-width: 128px; }
window.mind popover button.flat.menuitem.rv-filter-item.on { background: @k_raised; font-weight: 600; }
.rv-field { background: @k_bg; border: 1px solid @k_border; border-radius: 4px; padding: 9px 12px; }
.rv-held { background: @k_surface; border: 1px solid alpha(@k_coral, 0.55); border-radius: 6px; padding: 10px; }
.rv-held .rv-held-title { color: @k_coral; font-weight: 600; font-size: 12px; }
.rv-excerpt { background: @k_bg; border: 1px solid alpha(@k_coral, 0.55); border-radius: 4px; padding: 5px 9px; }
.rv-excerpt label { font-family: "JetBrains Mono", "DejaVu Sans Mono", monospace; font-size: 11px; color: @k_text2; min-height: 30px; }
.rv-conf { font-family: "JetBrains Mono", "DejaVu Sans Mono", monospace; font-size: 11px; color: @k_text2; }
.rv-conf.head { font-size: 12px; }
.rv-conf.warn { color: @k_gold; }
.chip.rv-taint { min-height: 12px; padding: 0 4px; font-size: 10px; font-weight: 600; background: @k_coral; border-color: @k_coral; color: @k_base; }
.xcard.rv-card { padding: 12px; }
.card.rv-origin { padding: 10px; }
.sh-bar.decision { padding: 10px; }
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
    /// What the detail scrolls: the chosen item, and the side column under it when the page has no room for it
    /// on the right.
    body: gtk::Box,
    side: gtk::Box,
    /// The page's width (0 until it is first allocated: the compact arrangement until then).
    width: Cell<i32>,
    /// The list column's width now (the design's 420 px when there is room).
    list_width: Cell<i32>,
    /// Narrow: "N na quarentena · nunca vão a agentes ›" over the list (the side column is hidden).
    held_banner: gtk::Button,
    layout: Cell<Layout>,
    /// Narrow: the chosen item fills the page (the list comes back with "‹ Fila").
    focused: Cell<bool>,
    /// Narrow: the person opened the chosen item (the automatic first choice is not marked in the list).
    picked: Cell<bool>,
    /// An item another screen opened (`Ctx::open_review`): it stays chosen even beyond the tab's first page.
    wanted: RefCell<Option<String>>,
    count: gtk::Label,
    /// The list's head (title, count, order or filter, banner, tabs), the rules around the rows and the foot: a
    /// card with insets when wide, flat on the page at 480 px.
    head_box: gtk::Box,
    rules: [gtk::Box; 2],
    scroll: gtk::ScrolledWindow,
    foot: gtk::Box,
    foot_note: gtk::Box,
    foot_reason: gtk::Label,
    batch: gtk::Button,
    order_note: gtk::Label,
    tabs: gtk::Box,
    /// The tabs as a menu ("Tudo ▾"): at 480 px, and wide when the counts make the row too long for the column.
    filter: gtk::MenuButton,
    filter_label: gtk::Label,
    filter_items: gtk::Box,
    /// Whether the tab row fits the wide column with the counts it shows now.
    tabs_fit: Cell<bool>,
    list: gtk::Box,
    more: gtk::Button,
    center: gtk::Box,
    held_box: gtk::Box,
    /// The quarantine card's title with the service's count ("QUARENTENA · 2", as the design).
    held_title: gtk::Label,
    approve: Rc<Approve>,
    reject: Rc<Act>,
    /// What rejecting the selected item does (it depends on the kind)
    reject_note: gtk::Label,
    tab: Cell<Tab>,
    /// The chosen tab's list, as the service pages it (`reviews --kind K` for each kind of the tab).
    page: RefCell<Option<Result<QueuePage, ApiError>>>,
    /// The service's count of every tab (`None` until it answers, or when it fails: no number is guessed).
    counts: RefCell<Option<TabCounts>>,
    held: RefCell<Option<HeldPage>>,
    selected: RefCell<Option<String>>,
    detail: RefCell<Detail>,
    state: RefCell<EngineState>,
    gen_list: Cell<u64>,
    gen_counts: Cell<u64>,
    gen_detail: Cell<u64>,
    gen_held: Cell<u64>,
    generation: Cell<u64>,
}

/// The wide list column (the design's 420 px) and the narrowest it gets when the page has no room for it.
const LIST_WIDE: i32 = 420;
const LIST_MIN: i32 = 260;
/// The side column (the design's 330 px) and the gap between the columns.
const SIDE_WIDE: i32 = 330;
const GAP: i32 = 10;
/// The least width of the detail beside the list and the side column: with less, the side column goes under the
/// detail.
const DETAIL_THREE: i32 = 460;
/// The least width of the detail beside the list alone: with less, the list gives way down to [`LIST_MIN`].
const DETAIL_TWO: i32 = 400;
/// From this width of the detail, the decision bar's note sits on the right of its buttons, as in the design.
const NOTE_BESIDE: i32 = 640;
/// What the tab row may take in a list column `list` px wide: inside its 11 px insets and its 1 px border.
fn tabs_room(list: i32) -> i32 {
    list - 2 * 11 - 2
}
/// A tab's side insets (`button.rv-tab` and `button.rv-tab.tight` in [`CSS`]).
const TAB_PAD: i32 = 10;
const TAB_PAD_TIGHT: i32 = 6;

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
        left.set_widget_name("review-list");
        left.set_hexpand(false);
        let head_box = vbox(0);
        let head = hbox(8);
        // the design's head row is as tall as its menu (28 px), wide or narrow
        head.set_size_request(-1, 28);
        let t = label(tr("Review queue"), &["sh-panel-title"]);
        line_height(&t, 18);
        t.set_valign(gtk::Align::Center);
        head.append(&t);
        let count = label("—", &["sh-count", "warn", "tnum"]);
        count.set_widget_name("review-count");
        count.set_valign(gtk::Align::Center);
        head.append(&count);
        head.append(&widgets::spacer());
        let order_note = label(tr("oldest first"), &["xnote"]);
        order_note.set_valign(gtk::Align::Center);
        head.append(&order_note);
        let filter_label = label(Tab::All.label(), &[]);
        let filter_inner = hbox(6);
        filter_inner.append(&filter_label);
        filter_inner.append(&icon("chevdown", 8, &["muted-fg"]));
        let filter = gtk::MenuButton::new();
        filter.add_css_class("rv-filter");
        filter.set_widget_name("review-filter");
        filter.set_child(Some(&filter_inner));
        filter.set_valign(gtk::Align::Center);
        filter.set_always_show_arrow(false);
        filter.set_visible(false);
        let filter_items = vbox(2);
        filter_items.set_widget_name("review-filter-items");
        let pop = gtk::Popover::new();
        pop.set_has_arrow(false);
        pop.set_child(Some(&filter_items));
        filter.set_popover(Some(&pop));
        head.append(&filter);
        head_box.append(&head);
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
        head_box.append(&held_banner);
        let tabs = hbox(2);
        tabs.set_margin_top(10);
        tabs.set_widget_name("review-tabs");
        head_box.append(&tabs);
        left.append(&head_box);
        let rule = || {
            let r = hbox(0);
            r.add_css_class("xdivider");
            r
        };
        let rules = [rule(), rule()];
        left.append(&rules[0]);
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
        scroll.set_child(Some(&lcol));
        left.append(&scroll);
        left.append(&rules[1]);
        let foot = hbox(8);
        let foot_note = hbox(8);
        foot_note.set_hexpand(true);
        let fi = icon("filter", 12, &["muted-fg"]);
        foot_note.append(&fi);
        let ft = widgets::ellipsized(tr("Batch only with a filter and a sample"), &["xnote"]);
        foot_note.append(&ft);
        foot.append(&foot_note);
        let batch = button(tr("Approve in batch…"), Btn::Secondary);
        batch.set_widget_name("btn-batch");
        batch.set_sensitive(false);
        batch.set_tooltip_text(Some(tr(
            "Not available yet: the service does not approve in batch.",
        )));
        foot.append(&batch);
        left.append(&foot);
        // the reason is written, not only in a tooltip (the side column with the batch card hides at 480 px)
        let foot_reason = widgets::wrapping(
            tr("Not available yet: the service does not approve in batch."),
            &["xnote"],
        );
        foot_reason.set_margin_top(4);
        left.append(&foot_reason);

        // middle: the chosen item, 10 px in and 12 px down as the design; its sections 16 px apart
        let center = vbox(16);
        center.set_widget_name("review-detail");
        center.set_hexpand(true);
        center.set_margin_start(10);
        center.set_margin_end(10);
        center.set_margin_top(12);
        let body = vbox(16);
        body.append(&center);
        let main_scroll = gtk::ScrolledWindow::new();
        main_scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        main_scroll.set_hexpand(true);
        main_scroll.set_vexpand(true);
        main_scroll.set_child(Some(&body));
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
        let (bar, reject_note) = decision_bar(
            &[&approve.button, &edit, &keep, &reject.button],
            crate::queue::reject_note(""),
        );
        reject_note.set_widget_name("reject-note");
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
        let open = gtk::Button::with_label(tr("open"));
        open.add_css_class("link");
        open.set_widget_name("btn-open-quarantine");
        {
            let c = ctx.clone();
            open.connect_clicked(move |_| c.go(Section::Quarantine));
        }
        let (qc, qb) =
            kit::section_card_with("review-quarantine", tr("Quarantine"), Some(open.upcast()));
        side_card(&qc, &qb);
        // the card's caps title, where the count goes
        let held_title = qc
            .first_child()
            .and_then(|head| head.first_child())
            .and_downcast::<gtk::Label>()
            .unwrap_or_else(|| label("", &[]));
        qb.append(&widgets::wrapping(
            tr("Text that gives orders or imitates the system is held here before being indexed. It never goes to an agent; no approval removes the taint."),
            &["xnote"],
        ));
        let held_box = vbox(8);
        held_box.set_widget_name("review-held");
        qb.append(&held_box);
        super::approve::loose_title(&qc);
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
        side_card(&bc, &bb);
        super::approve::loose_title(&bc);
        side.append(&bc);

        columns.append(&left);
        columns.append(&mid);
        columns.append(&side);

        let page = Rc::new_cyclic(|me| ReviewPage {
            me: me.clone(),
            root,
            ctx,
            columns,
            left,
            mid,
            body,
            side,
            width: Cell::new(0),
            list_width: Cell::new(LIST_MIN),
            held_banner,
            layout: Cell::new(Layout::Wide),
            focused: Cell::new(false),
            picked: Cell::new(false),
            wanted: RefCell::new(None),
            count,
            head_box,
            rules,
            scroll,
            foot,
            foot_note,
            foot_reason,
            batch,
            order_note,
            tabs,
            filter,
            filter_label,
            filter_items,
            tabs_fit: Cell::new(true),
            list,
            more,
            center,
            held_box,
            held_title,
            approve,
            reject,
            reject_note,
            tab: Cell::new(Tab::All),
            page: RefCell::new(None),
            counts: RefCell::new(None),
            held: RefCell::new(None),
            selected: RefCell::new(None),
            detail: RefCell::new(Detail::None),
            state: RefCell::new(EngineState::Starting),
            gen_list: Cell::new(0),
            gen_counts: Cell::new(0),
            gen_detail: Cell::new(0),
            gen_held: Cell::new(0),
            generation: Cell::new(0),
        });
        let w = Rc::downgrade(&page);
        page.root
            .append(&super::approve::watch_width(&page.columns, move |width| {
                if let Some(p) = w.upgrade() {
                    p.width.set(width);
                    p.place();
                }
            }));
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
        page.shape_list();
        page.render_list();
        page.render_detail();
        page.test_aid();
        page
    }

    /// Test aid for the captures, never set in the real app: `KALANGO_MIND_ABA_FILA=<tab key>` opens the queue on
    /// that tab, `menu` opens the "Tudo ▾" menu 3.5 s after the start (the counts are in by then; the menu opens
    /// under itself, centred: on X11 any other placement of a popover keeps it from showing).
    fn test_aid(self: &Rc<Self>) {
        let Ok(v) = std::env::var("KALANGO_MIND_ABA_FILA") else {
            return;
        };
        if let Some(t) = Tab::ALL.into_iter().find(|t| t.key() == v) {
            self.tab.set(t);
        } else if v == "menu" {
            let menu = self.filter.clone();
            gtk::glib::timeout_add_local_once(std::time::Duration::from_millis(3500), move || {
                menu.popup();
            });
        }
    }

    fn next(&self) -> u64 {
        let g = self.generation.get() + 1;
        self.generation.set(g);
        g
    }

    /// The chosen tab from its first page, the counts of every tab and the quarantine.
    fn refresh(&self) {
        self.load_tab(false);
        let g = self.next();
        self.gen_counts.set(g);
        extra::submit(&self.ctx, KEY, g, queue::tab_counts);
        let g = self.next();
        self.gen_held.set(g);
        extra::submit(&self.ctx, KEY, g, queue::quarantine);
    }

    /// The first page of the chosen tab from the service. `clear`: the rows of another tab leave at once.
    fn load_tab(&self, clear: bool) {
        let tab = self.tab.get();
        if clear {
            *self.page.borrow_mut() = None;
        }
        let g = self.next();
        self.gen_list.set(g);
        extra::submit(&self.ctx, KEY, g, move |sock| {
            queue::tab_page(sock, tab, &tab.start())
        });
    }

    /// The next page of the chosen tab, from where each of its kinds stopped.
    fn load_more(&self) {
        let (tab, cursors) = match &*self.page.borrow() {
            Some(Ok(p)) => (p.tab, p.cursors.clone()),
            _ => return,
        };
        let g = self.next();
        self.gen_list.set(g);
        self.more.set_sensitive(false);
        extra::submit(&self.ctx, KEY, g, move |sock| {
            queue::tab_page(sock, tab, &cursors)
        });
    }

    fn choose(self: &Rc<Self>, t: Tab) {
        if t == self.tab.get() {
            return;
        }
        self.tab.set(t);
        self.wanted.take();
        self.load_tab(true);
        self.render_list();
    }

    /// The count of a tab: the service's totals, or the total of the tab's own list while they are not there.
    fn count_of(&self, t: Tab) -> Option<u64> {
        if let Some(n) = self.counts.borrow().as_ref().and_then(|c| c.get(t)) {
            return Some(n);
        }
        match &*self.page.borrow() {
            Some(Ok(p)) if p.tab == t => Some(p.total),
            _ => None,
        }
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
        // the tab row when it fits the wide column; otherwise the same tabs in the "Tudo ▾" menu
        let row = wide && self.tabs_fit.get();
        self.tabs.set_visible(row);
        self.order_note.set_visible(row);
        self.filter.set_visible(!row);
    }

    /// Fits the wide columns to the page's width: the design's three columns when the detail keeps
    /// [`DETAIL_THREE`] between the list and the side column; otherwise the side column goes under the detail and
    /// the list gives way (down to [`LIST_MIN`]) so the detail keeps [`DETAIL_TWO`]. The tab row and the decision
    /// bar's note follow the room their column has. Narrow: the list or the item fills the page.
    fn place(&self) {
        let wide = self.layout.get() == Layout::Wide;
        let width = self.width.get();
        let three = wide && width >= LIST_WIDE + DETAIL_THREE + SIDE_WIDE + 2 * GAP;
        let list = if three {
            LIST_WIDE
        } else {
            (width - GAP - DETAIL_TWO).clamp(LIST_MIN, LIST_WIDE)
        };
        let detail = width - list - GAP - if three { SIDE_WIDE + GAP } else { 0 };
        self.left.set_size_request(if wide { list } else { -1 }, -1);
        self.side
            .set_size_request(if three { SIDE_WIDE } else { -1 }, -1);
        // the side column beside the detail (wide with room, or hidden at 480 px) or under it
        let (into, at): (&gtk::Box, i32) = if three || !wide {
            (&self.columns, 0)
        } else {
            (&self.body, 10)
        };
        if self.side.parent().as_ref() != Some(into.upcast_ref()) {
            if let Some(p) = self.side.parent().and_downcast::<gtk::Box>() {
                p.remove(&self.side);
            }
            into.append(&self.side);
        }
        self.side.set_margin_start(at);
        self.side.set_margin_end(at);
        self.side.set_margin_bottom(at);
        super::approve::decision_note_below(&self.reject_note, wide && detail < NOTE_BESIDE);
        if wide && self.list_width.replace(list) != list {
            // the tab row is measured again against the column's new room
            if let Some(me) = self.me.upgrade() {
                me.render_head();
            }
        }
    }

    /// Wide: the design's card (12 px insets, the rows 6 px from its edge, rules under the head and over the foot;
    /// the card's 1 px border is one of those px). Narrow: the list lies on the page, and "Aprovar em lote…" takes
    /// the whole width.
    fn shape_list(&self) {
        let wide = self.layout.get() == Layout::Wide;
        if wide {
            self.left.add_css_class("rv-list-card");
        } else {
            self.left.remove_css_class("rv-list-card");
        }
        let (pad, inset) = if wide { (11, 5) } else { (0, 0) };
        for w in [
            self.head_box.upcast_ref::<gtk::Widget>(),
            self.foot.upcast_ref(),
            self.foot_reason.upcast_ref(),
        ] {
            w.set_margin_start(pad);
            w.set_margin_end(pad);
        }
        self.head_box.set_margin_top(pad);
        self.head_box.set_margin_bottom(10);
        for r in &self.rules {
            r.set_visible(wide);
        }
        self.scroll.set_margin_start(inset);
        self.scroll.set_margin_end(inset);
        // under the rule, not the border: the full 6 px
        self.scroll.set_margin_top(if wide { 6 } else { 0 });
        self.foot.set_margin_top(if wide { 6 } else { 10 });
        self.foot.set_margin_bottom(if wide { 6 } else { 0 });
        self.foot_reason
            .set_margin_bottom(if wide { 10 } else { 0 });
        self.foot_note.set_visible(wide);
        self.batch.set_hexpand(!wide);
        // the design's 480 px button reads from the left
        if let Some(l) = self.batch.child().and_downcast::<gtk::Label>() {
            l.set_xalign(if wide { 0.5 } else { 0.0 });
        }
    }

    /// Keeps the chosen item when the tab still shows it; otherwise the tab's first item, or nothing (an empty tab
    /// never shows an item of another tab).
    fn fit_selection(self: &Rc<Self>) {
        let rows = self.visible_rows();
        let sel = self.selected.borrow().clone();
        let wanted = self.wanted.borrow().clone();
        if sel.is_some_and(|s| rows.iter().any(|r| r.item.id == s) || wanted == Some(s)) {
            self.render_list();
            return;
        }
        match rows.first() {
            Some(r) => {
                let id = r.item.id.clone();
                self.picked.set(false);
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

    /// The chosen tab's rows (its own page from the service; nothing while it loads). A row of another kind never
    /// shows, even if a service answered without filtering.
    fn visible_rows(&self) -> Vec<ReviewRow> {
        let tab = self.tab.get();
        match &*self.page.borrow() {
            Some(Ok(p)) if p.tab == tab => p
                .rows
                .iter()
                .filter(|r| tab.holds(&r.item.kind))
                .cloned()
                .collect(),
            _ => Vec::new(),
        }
    }

    /// The head of the list: the queue's count, the tab row and the "Tudo ▾" menu, with the service's counts.
    fn render_head(self: &Rc<Self>) {
        self.count.set_text(
            &self
                .count_of(Tab::All)
                .map_or_else(|| "—".to_owned(), crate::vault_view::group),
        );
        let current = self.tab.get();
        self.filter_label.set_text(current.label());
        widgets::clear(&self.tabs);
        widgets::clear(&self.filter_items);
        let mut need = 0;
        for t in Tab::ALL {
            let n = self.count_of(t).map(crate::vault_view::group);
            // no number when the service did not count it (never a count of what happens to be loaded)
            let text = match &n {
                Some(n) => format!("{} {n}", t.label()),
                None => t.label().to_owned(),
            };
            let b = gtk::Button::with_label(&text);
            b.add_css_class("rv-tab");
            b.set_widget_name(&format!("tab-{}", t.key()));
            if t == current {
                b.add_css_class("on");
            }
            let w = Rc::downgrade(self);
            b.connect_clicked(move |_| {
                if let Some(p) = w.upgrade() {
                    p.choose(t);
                }
            });
            self.tabs.append(&b);
            need += b.measure(gtk::Orientation::Horizontal, -1).0 + self.tabs.spacing();

            let item = gtk::Button::new();
            item.add_css_class("menuitem");
            item.add_css_class("flat");
            item.add_css_class("rv-filter-item");
            item.set_widget_name(&format!("filter-{}", t.key()));
            if t == current {
                item.add_css_class("on");
            }
            let row = hbox(10);
            let l = label(t.label(), &[]);
            l.set_hexpand(true);
            row.append(&l);
            if let Some(n) = &n {
                row.append(&label(n, &["tnum", "muted"]));
            }
            item.set_child(Some(&row));
            let w = Rc::downgrade(self);
            let menu = self.filter.clone();
            item.connect_clicked(move |_| {
                menu.popdown();
                if let Some(p) = w.upgrade() {
                    p.choose(t);
                }
            });
            self.filter_items.append(&item);
        }
        // the design's 10 px insets, 6 px when the counts make the row long (the design's own row of one-digit
        // counts already passes its 396 px), the menu when not even that fits
        let need = need - self.tabs.spacing();
        let spare = 2 * (TAB_PAD - TAB_PAD_TIGHT) * Tab::ALL.len() as i32;
        let room = tabs_room(self.list_width.get());
        let tight = need > room && need - spare <= room;
        if tight {
            let mut c = self.tabs.first_child();
            while let Some(w) = c {
                w.add_css_class("tight");
                c = w.next_sibling();
            }
        }
        self.tabs_fit
            .set(need - if tight { spare } else { 0 } <= room);
        self.arrange();
    }

    fn render_list(self: &Rc<Self>) {
        self.render_head();
        widgets::clear(&self.list);
        let state = self.state.borrow().clone();
        let page_total = match &*self.page.borrow() {
            Some(Ok(p)) => Some((p.total, p.rows.len())),
            _ => None,
        };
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
        let tab = self.tab.get();
        if matches!(&*self.page.borrow(), Some(Ok(_))) && rows.is_empty() {
            let (t, x) = if tab == Tab::All {
                (tr("Nothing waits for you"), tr("What the agents propose and what the vault needs you to decide appears here."))
            } else {
                (
                    tr("Nothing in this tab"),
                    tr("The other tabs may have items."),
                )
            };
            let empty = kit::empty_block("review-empty", "check", t, x);
            // lessons and merges are the plan's kinds: the service filters them but never writes one yet
            if let (Some(why), Some(col)) =
                (not_yet(tab), empty.last_child().and_downcast::<gtk::Box>())
            {
                let chip = kit::soon_chip(why);
                chip.set_halign(gtk::Align::Start);
                chip.set_margin_top(6);
                col.append(&chip);
                let s = widgets::wrapping(why, &["xnote"]);
                s.set_widget_name("review-tab-soon");
                col.append(&s);
            }
            self.list.append(&empty);
        }
        let selected = self.selected.borrow().clone();
        // narrow: only an item the person opened is marked (the design's 480 px list marks none)
        let mark = self.layout.get() == Layout::Wide || self.picked.get();
        for (i, r) in rows.iter().enumerate() {
            let on = mark && selected.as_deref() == Some(r.item.id.as_str());
            self.list.append(&self.row(i, r, on));
        }
        self.more.set_sensitive(true);
        self.more
            .set_visible(page_total.is_some_and(|(t, n)| t > n as u64));
    }

    fn row(self: &Rc<Self>, i: usize, r: &ReviewRow, on: bool) -> gtk::Button {
        let b = gtk::Button::new();
        b.add_css_class("flat");
        b.add_css_class("rv-row");
        if on {
            b.add_css_class("sel");
        }
        b.set_widget_name(&format!("review-row-{i}"));
        let row = hbox(8);
        // the batch selection box (the batch waits for R3), or the lock of what never goes in a batch
        let mark: gtk::Widget = if queue::batchable(&r.item) {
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
        // the design's row title is a 15 px line
        line_height(&title, 15);
        col.append(&title);
        let meta = hbox(6);
        meta.append(&widgets::chip(&queue::kind_chip(&r.item.kind)));
        meta.append(&widgets::ellipsized(
            &queue::row_origin(&r.item),
            &["xnote"],
        ));
        // the service's confidence at the row's end, only when it gives a number (the design's mono figure)
        if let Some((n, tone)) = r.fact.as_ref().and_then(queue::confidence_mark) {
            let c = confidence_label(&n, tone, false);
            c.set_widget_name(&format!("review-row-confidence-{i}"));
            meta.append(&c);
        }
        col.append(&meta);
        if !r.item.taint.is_empty() {
            // the chips wrap in a narrow list instead of widening it
            let chips: Vec<crate::vm::Chip> = r
                .item
                .taint
                .iter()
                .map(|k| {
                    let mut c =
                        crate::vm::Chip::new(crate::explore::taint_kind_label(k), Tone::Error);
                    c.icon = Some("alert");
                    c
                })
                .collect();
            let t = chips_flow(&chips, 0);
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
                p.picked.set(true);
                p.select(&id);
            }
        });
        b
    }

    fn render_detail(self: &Rc<Self>) {
        widgets::clear(&self.center);
        self.reject_note.set_label(queue::reject_note(""));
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
        self.reject_note.set_label(queue::reject_note(&d.item.kind));
        self.approve
            .set_review(Some(&d.item.id), decide.approve.clone());
        self.reject
            .set_target(Some(&d.item.id), decide.reject.clone());

        // the item's head: chips, title and note, 8 px apart (the design's sections are 16 px apart)
        let item_head = vbox(8);
        let top = hbox(8);
        // the chips wrap when the detail is narrow (a line of them would set its minimum width); the service's
        // confidence follows the state of the fact, as the design
        let list = queue::detail_chips(d);
        let chips = chips_flow(&list, 1 + usize::from(d.fact.is_some()));
        if let Some((n, tone)) = d.fact.as_ref().and_then(queue::confidence_mark) {
            let c = confidence_label(&n, tone, true);
            c.set_widget_name("review-confidence");
            let status = chips.first_child().and_then(|k| k.next_sibling());
            chips.insert_child_after(&c, status.as_ref());
        }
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
        item_head.append(&top);
        let title = widgets::wrapping(
            &queue::row_title(&ReviewRow {
                item: d.item.clone(),
                fact: d.fact.clone(),
            }),
            &["title22"],
        );
        line_height(&title, 27);
        title.set_widget_name("review-title");
        title.set_selectable(true);
        item_head.append(&title);
        if let Some(n) = queue::note_name(&d.item.reference) {
            // a long note name wraps instead of setting the detail's minimum width
            item_head.append(&widgets::wrapping(
                &trf("note {name}", &[("name", n)]),
                &["t12", "muted"],
            ));
        }
        self.center.append(&item_head);

        // the source first: its title 8 px over the cards
        let source = vbox(8);
        let head = hbox(8);
        let caps = kit::caps(tr("Where it came from (the source first)"));
        super::approve::loose_caps(&caps);
        head.append(&caps);
        head.append(&widgets::spacer());
        let evidence = d.fact.as_ref().map_or(0, |a| a.evidence_detail.len());
        // no count when there is none: the card below says where the request came from
        if evidence > 0 {
            head.append(&label(
                &trf("evidence: {n}", &[("n", evidence.to_string())]),
                &["xnote"],
            ));
        }
        source.append(&head);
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
        source.append(&sources);
        self.center.append(&source);

        // a review about the vault (a link, a copy, a merge mark...) has no text that goes to memory: the person
        // opens the note and decides there, or rejects it here
        if d.fact.is_none() {
            let (vc, vb) = kit::section_card("review-vault", tr("What to decide"), None);
            vc.add_css_class("rv-card");
            super::approve::loose_title(&vc);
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
        tc.add_css_class("rv-card");
        super::approve::loose_title(&tc);
        let text = d
            .fact
            .as_ref()
            .map_or_else(|| queue::reason_text(&d.item.reason), |a| a.text.clone());
        tb.append(&field(tr("Text"), &text));
        let two = widgets::flow(220, 10);
        let scope = d
            .fact
            .as_ref()
            .and_then(|a| a.scope.as_deref())
            .map_or_else(|| "—".to_owned(), crate::explore::scope_label);
        let sens = d
            .fact
            .as_ref()
            .and_then(|a| a.sensitivity.as_deref())
            .map_or_else(|| "—".to_owned(), crate::explore::sensitivity_label);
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
        // no count while the service has not answered (never a guess)
        let title = held.as_ref().map_or_else(
            || tr("Quarantine").to_owned(),
            |h| {
                trf(
                    "Quarantine · {n}",
                    &[("n", crate::vault_view::group(h.total))],
                )
            },
        );
        self.held_title.set_text(&title.to_uppercase());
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
            // the design's banner is 33 px: a 15 px line in 8 px insets
            line_height(&t, 15);
            t.set_hexpand(true);
            b.append(&t);
            let more = label("›", &["muted"]);
            line_height(&more, 15);
            b.append(&more);
            b
        }));
        self.held_banner
            .set_visible(self.layout.get() == Layout::Narrow && h.total > 0);
        // the design's card: reason and date, the excerpt in two lines at most, where it came from
        for item in h.items.iter().take(2) {
            let c = vbox(8);
            c.add_css_class("rv-held");
            let t = hbox(6);
            t.append(&icon("shield", 12, &["error-fg"]));
            let ht = widgets::ellipsized(&queue::held_title(&item.reason), &["rv-held-title"]);
            line_height(&ht, 15);
            t.append(&ht);
            t.append(&label(
                &crate::dates::short(&item.created_at),
                &["xnote", "tnum"],
            ));
            c.append(&t);
            // one paragraph in two 15 px lines (the height `.rv-excerpt label` gives it), the end ellipsized. An
            // inscription asks for no width of its own: a wrapping label, measured for the height of the columns,
            // would ask for its whole text's width and widen the side column past the design's 330 px
            let ex = gtk::Inscription::new(Some(&queue::one_paragraph(&item.excerpt)));
            ex.set_min_chars(1);
            ex.set_nat_chars(1);
            ex.set_min_lines(1);
            ex.set_nat_lines(1);
            ex.set_text_overflow(gtk::InscriptionOverflow::EllipsizeEnd);
            ex.set_xalign(0.0);
            ex.set_yalign(0.0);
            ex.set_hexpand(true);
            let lines = gtk::pango::AttrList::new();
            lines.insert(gtk::pango::AttrInt::new_line_height_absolute(
                15 * gtk::pango::SCALE,
            ));
            ex.set_attributes(Some(&lines));
            let exb = hbox(0);
            exb.add_css_class("rv-excerpt");
            exb.append(&ex);
            c.append(&exb);
            let src = hbox(6);
            src.append(&icon("doc", 11, &["muted-fg"]));
            src.append(&widgets::ellipsized(
                &queue::held_source(item).0,
                &["xnote"],
            ));
            c.append(&src);
            self.held_box.append(&c);
        }
    }
}

/// Why a tab is empty for now: the service filters its kind (`reviews --kind`) but writes no review of it yet.
fn not_yet(tab: Tab) -> Option<&'static str> {
    match tab {
        Tab::Lessons => Some(tr(
            "Not available yet: the service does not propose lessons for review.",
        )),
        Tab::Merges => Some(tr(
            "Not available yet: the service does not propose merges for review.",
        )),
        _ => None,
    }
}

/// Chips 6 px apart at their own width, wrapped onto more lines when the space is short (never setting the column's
/// minimum), the chips from `taint_from` on as the design's filled coral marks of outside content.
pub(super) fn chips_flow(chips: &[crate::vm::Chip], taint_from: usize) -> gtk::Box {
    let f = super::approve::wrap_row(6, 6);
    for (i, c) in chips.iter().enumerate() {
        let w = widgets::chip(c);
        if i >= taint_from {
            w.add_css_class("rv-taint");
        }
        f.append(&w);
    }
    f
}

/// The service's confidence as the design writes it: a mono figure, gold for a hypothesis and muted otherwise
/// (12 px over the item, 11 px in a row).
fn confidence_label(n: &str, tone: Tone, head: bool) -> gtk::Label {
    let mut classes = vec!["rv-conf", "tnum"];
    if head {
        classes.push("head");
    }
    if tone == Tone::Warn {
        classes.push("warn");
    }
    let l = label(n, &classes);
    l.set_valign(gtk::Align::Center);
    l
}

/// A card of the side column: the design's 12 px padding, 8 px under its title and between its rows.
fn side_card(card: &gtk::Box, body: &gtk::Box) {
    card.add_css_class("rv-card");
    body.set_margin_top(8);
    body.set_spacing(8);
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
/// The head of the source card: icon, title and tone for why the item is in the queue.
fn origin(reason: &str) -> (&'static str, &'static str, Tone) {
    match reason {
        "lembrar" => ("check", tr("You typed this request"), Tone::Ok),
        "colado" => ("alert", tr("Text pasted from elsewhere"), Tone::Error),
        // a model's restatement: never the person's own words, whatever it says
        "agente" => ("alert", tr("An agent proposed this"), Tone::Warn),
        "agente_descartada" => ("trash", tr("Discarded on its own"), Tone::Neutral),
        _ => ("doc", tr("A note of the vault"), Tone::Neutral),
    }
}

fn origin_card(d: &ReviewDetail) -> gtk::Box {
    let card = vbox(8);
    card.add_css_class("card");
    // the design's source card: 10 px inside its border
    card.add_css_class("rv-origin");
    card.set_widget_name("review-origin");
    let head = hbox(8);
    let (ic, title, tone) = origin(&d.item.reason);
    head.append(&icon(
        ic,
        13,
        &[match tone {
            Tone::Ok => "ok-fg",
            Tone::Error => "error-fg",
            Tone::Warn => "warn-fg",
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
        // another screen asked for a tab and, maybe, one of its items (the vault's conflicts)
        let asked = self.ctx.review.borrow_mut().take();
        if let (Some((tab, item)), Some(me)) = (asked, self.me.upgrade()) {
            me.tab.set(tab);
            *me.wanted.borrow_mut() = item.clone();
            me.focused.set(item.is_some());
            me.arrange();
            if let Some(id) = item {
                me.picked.set(true);
                me.select(&id);
            }
            me.render_list();
        }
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
        self.left.set_vexpand(true);
        self.place();
        self.shape_list();
        self.arrange();
        // the marks and the menu follow the layout
        if let Some(me) = self.me.upgrade() {
            me.render_list();
        }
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
                        // a "show more" page appends to what the same tab lists
                        if p.offset > 0 {
                            if let Some(Ok(old)) = &*self.page.borrow() {
                                if old.tab == p.tab {
                                    let mut rows = old.rows.clone();
                                    rows.append(&mut p.rows);
                                    p.rows = rows;
                                }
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
        let payload = match extra::take_or::<TabCounts>(payload) {
            Ok(r) => {
                if generation == self.gen_counts.get() {
                    *self.counts.borrow_mut() = r.ok();
                    me.render_head();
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

#[cfg(test)]
mod origin_tests {
    use super::*;

    #[test]
    fn an_agents_proposal_never_looks_like_a_note_or_the_persons_own() {
        let (icon, title, tone) = origin("agente");
        assert_eq!((icon, tone), ("alert", Tone::Warn));
        assert_ne!(title, origin("").1);
        assert_ne!(title, origin("lembrar").1);
        // one the service discarded is neither the agent's waiting proposal nor anything to confirm
        let (_, discarded, tone) = origin("agente_descartada");
        assert_ne!(discarded, title);
        assert_eq!(tone, Tone::Neutral);
    }
}
