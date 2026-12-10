//! "Quarentena" (docs/TELAS.md §3.1 item 9; design "Mind · Quarentena"): the held excerpts on the left, the chosen
//! one in the middle (why it is held, its text, where it came from) and the decisions at the foot. The app is the only
//! legitimate reader of these excerpts: no agent tool lists them.
//!
//! Real today: the list (`quarantine list`) and "Apagar o trecho" (`quarantine drop`, the same erase as "Esquecer").
//! "Bloquear a fonte" waits for the service. There is no "release to the agent": the service's `release` (the
//! excerpt becomes ordinary outside text) is not offered, as the design says.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::prelude::*;

use super::approve::{decision_bar, two_click, Act};
use super::extra::{self, Page};
use super::forget::banner;
use super::kit;
use super::parts;
use super::widgets::{self, button, hbox, icon, label, line_height, vbox, Kind as Btn};
use super::{Ctx, Layout};
use crate::api::ApiError;
use crate::i18n::{tr, trf};
use crate::queue::{self, Held, HeldPage};
use crate::vm::{Chip, EngineState, Tone};

pub const KEY: &str = "quarantine";

pub const CSS: &str = r#"
.qt-list { background: @k_surface; border: 1px solid @k_border; border-radius: 8px; }
.xcard.qt-section { padding: 12px; }
.qt-row { padding: 8px 10px; border-radius: 6px; }
window.mind button.flat.qt-row.sel { background: @k_raised; }
.qt-row .qt-title { color: @k_coral; font-weight: 600; font-size: 12px; }
.qt-excerpt { background: @k_bg; border: 1px solid @k_coral; border-radius: 6px; padding: 7px 13px; }
.qt-excerpt label { color: @k_coral; }
.qt-card { background: @k_surface; border: 1px solid alpha(@k_coral, 0.75); border-radius: 8px; padding: 10px; }
.qt-card .qt-title { color: @k_coral; font-weight: 600; font-size: 12px; }
.qt-card .qt-excerpt { border-radius: 4px; padding: 5px 9px; }
.qt-card .qt-excerpt label { color: @k_text2; }
"#;

/// The design's list head: 48 px wide (with the card's top border), the height of its menu (28 px) at 480 px.
const HEAD_WIDE: i32 = 47;
const HEAD_NARROW: i32 = 28;

/// The wide list column (the design's 380 px) and the narrowest it gets when the page has no room for it.
const LIST_WIDE: i32 = 380;
const LIST_MIN: i32 = 260;
/// The least width of the excerpt beside the list: with less, the list gives way down to [`LIST_MIN`].
const DETAIL_MIN: i32 = 400;
/// From this width of the excerpt, the decision bar's note sits on the right of its buttons, as in the design.
const NOTE_BESIDE: i32 = 600;
const GAP: i32 = 10;

/// Answers of "Mostrar mais" and of a card's own "Apagar" (the narrow list).
const MORE: &str = "quarantine-more";
const CARD_DROP: &str = "quarantine-card-drop";

pub struct QuarantinePage {
    me: std::rc::Weak<QuarantinePage>,
    root: gtk::Box,
    ctx: Rc<Ctx>,
    columns: gtk::Box,
    left: gtk::Box,
    mid: gtk::Box,
    back: gtk::Button,
    /// The decision bar's note (on the right of the buttons, or under them when the detail is narrow).
    note: gtk::Label,
    layout: Cell<Layout>,
    /// The page's width (0 until it is first allocated: the compact arrangement until then).
    width: Cell<i32>,
    /// Narrow: the chosen excerpt fills the page (the list comes back with "‹ Quarentena").
    focused: Cell<bool>,
    count: gtk::Label,
    /// The list's head, its rows' scroller and the rows: a card with insets when wide, flat on the page at 480 px.
    head: gtk::Box,
    scroll: gtk::ScrolledWindow,
    list: gtk::Box,
    center: gtk::Box,
    drop: Rc<Act>,
    page: RefCell<Option<Result<HeldPage, ApiError>>>,
    selected: RefCell<Option<String>>,
    state: RefCell<EngineState>,
    generation: Cell<u64>,
    more_generation: Cell<u64>,
}

impl QuarantinePage {
    pub fn build(ctx: Rc<Ctx>) -> Rc<dyn Page> {
        let root = vbox(0);
        root.set_hexpand(true);
        root.set_vexpand(true);
        root.set_widget_name(KEY);
        let columns = hbox(10);
        columns.set_hexpand(true);
        columns.set_vexpand(true);

        let left = vbox(0);
        left.set_widget_name("quarantine-list");
        left.set_hexpand(false);
        let head = hbox(8);
        let t = label(tr("Quarantine"), &["sh-panel-title"]);
        line_height(&t, 18);
        t.set_valign(gtk::Align::Center);
        head.append(&t);
        let count = label("—", &["sh-count", "error", "tnum"]);
        count.set_widget_name("quarantine-count");
        count.set_valign(gtk::Align::Center);
        head.append(&count);
        head.append(&widgets::spacer());
        left.append(&head);
        let list = vbox(2);
        list.set_widget_name("quarantine-rows");
        let scroll = gtk::ScrolledWindow::new();
        scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scroll.set_vexpand(true);
        scroll.set_child(Some(&list));
        left.append(&scroll);

        // the chosen excerpt, 10 px in and 12 px down as the design; its blocks 14 px apart
        let center = vbox(14);
        center.set_widget_name("quarantine-detail");
        center.set_hexpand(true);
        center.set_margin_start(10);
        center.set_margin_end(10);
        center.set_margin_top(12);
        let main_scroll = gtk::ScrolledWindow::new();
        main_scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        main_scroll.set_hexpand(true);
        main_scroll.set_vexpand(true);
        main_scroll.set_child(Some(&center));
        let drop = Act::new(
            ctx.clone(),
            "quarantine-drop",
            tr("Delete the excerpt"),
            tr("Delete for good?"),
            Btn::Danger,
            queue::drop_held,
        );
        drop.button.set_widget_name("btn-drop");
        let block = button(tr("Block the source"), Btn::Secondary);
        block.set_sensitive(false);
        block.set_tooltip_text(Some(tr(
            "Not available yet: the service does not block sources.",
        )));
        let (bar, note) = decision_bar(
            &[&drop.button, &block],
            tr("There is no “release to the agent”."),
        );
        bar.append(&widgets::wrapping(
            tr("“Block the source” is not available yet: the service does not block sources."),
            &["xnote"],
        ));
        let mid = vbox(10);
        mid.set_hexpand(true);
        let back = button(tr("‹ Quarantine"), Btn::Flat);
        back.set_widget_name("btn-back-to-quarantine");
        back.set_halign(gtk::Align::Start);
        back.set_visible(false);
        mid.append(&back);
        mid.append(&main_scroll);
        mid.append(&bar);

        columns.append(&left);
        columns.append(&mid);
        let page = Rc::new_cyclic(|me| QuarantinePage {
            me: me.clone(),
            root,
            ctx,
            columns,
            left,
            mid,
            back,
            note,
            layout: Cell::new(Layout::Wide),
            width: Cell::new(0),
            focused: Cell::new(false),
            count,
            head,
            scroll,
            list,
            center,
            drop,
            page: RefCell::new(None),
            selected: RefCell::new(None),
            state: RefCell::new(EngineState::Starting),
            generation: Cell::new(0),
            more_generation: Cell::new(0),
        });
        let w = Rc::downgrade(&page);
        page.ctx.on_answer(
            MORE,
            Rc::new(move |g, payload| {
                let Some(p) = w.upgrade() else { return };
                if g != p.more_generation.get() {
                    return;
                }
                match extra::take::<HeldPage>(payload) {
                    Some(Ok(more)) => {
                        if let Some(Ok(cur)) = &mut *p.page.borrow_mut() {
                            for h in more.items {
                                if !cur.items.iter().any(|x| x.id == h.id) {
                                    cur.items.push(h);
                                }
                            }
                            cur.total = more.total;
                        }
                        p.render();
                    }
                    Some(Err(e)) => p.ctx.toast(&crate::explore::error_text(&e), Tone::Error),
                    None => {}
                }
            }),
        );
        let w = Rc::downgrade(&page);
        page.ctx.on_answer(
            CARD_DROP,
            Rc::new(move |_, payload| {
                let Some(p) = w.upgrade() else { return };
                match extra::take::<()>(payload) {
                    Some(Ok(())) => {
                        p.ctx.toast(tr("The excerpt was erased."), Tone::Ok);
                        p.refresh();
                        p.ctx.refresh();
                    }
                    Some(Err(e)) => {
                        p.ctx.toast(&crate::explore::error_text(&e), Tone::Error);
                        p.render();
                    }
                    None => {}
                }
            }),
        );
        let w = Rc::downgrade(&page);
        page.root
            .append(&super::approve::watch_width(&page.columns, move |width| {
                if let Some(p) = w.upgrade() {
                    p.width.set(width);
                    p.place();
                }
            }));
        let w = Rc::downgrade(&page);
        page.back.connect_clicked(move |_| {
            if let Some(p) = w.upgrade() {
                p.focused.set(false);
                p.arrange();
            }
        });
        let w = Rc::downgrade(&page);
        page.drop.on_done(move |target, r| {
            if let Some(p) = w.upgrade() {
                match r {
                    Ok(()) => {
                        p.ctx.toast(tr("The excerpt was erased."), Tone::Ok);
                        if p.selected.borrow().as_deref() == Some(target) {
                            *p.selected.borrow_mut() = None;
                            p.focused.set(false);
                        }
                        p.arrange();
                        p.refresh();
                        p.ctx.refresh();
                    }
                    Err(e) => p.ctx.toast(&crate::explore::error_text(&e), Tone::Error),
                }
            }
        });
        page.shape_list();
        page.render();
        page
    }

    /// Wide: list and excerpt side by side. Narrow: the list, or the chosen excerpt with "‹ Quarentena".
    fn arrange(&self) {
        let wide = self.layout.get() == Layout::Wide;
        let focused = !wide && self.focused.get();
        self.left.set_visible(wide || !focused);
        self.mid.set_visible(wide || focused);
        self.back.set_visible(focused);
    }

    /// Wide: the design's card (the head 48 px tall with the title 14 px in, the rows 6 px from its edge; the card's
    /// 1 px border is one of those px), the rows 2 px apart. Narrow: no card, the list lies on the page as the
    /// design's 480 px screen: the head as tall as its menu, then the rule and the cards 10 px under it, 8 px apart.
    fn shape_list(&self) {
        let wide = self.layout.get() == Layout::Wide;
        if wide {
            self.left.add_css_class("qt-list");
        } else {
            self.left.remove_css_class("qt-list");
        }
        self.head
            .set_size_request(-1, if wide { HEAD_WIDE } else { HEAD_NARROW });
        self.head.set_margin_start(if wide { 13 } else { 0 });
        self.head.set_margin_end(if wide { 11 } else { 0 });
        let inset = if wide { 5 } else { 0 };
        self.scroll.set_margin_start(inset);
        self.scroll.set_margin_end(inset);
        self.scroll.set_margin_top(if wide { 6 } else { 10 });
        self.list.set_spacing(if wide { 2 } else { 8 });
    }

    /// Fits the wide columns to the page's width: the design's 380 px list while the excerpt keeps
    /// [`DETAIL_MIN`] beside it; with less room the list gives way (down to [`LIST_MIN`]) and the decision bar's
    /// note goes under its buttons. Narrow: the list or the excerpt fills the page.
    fn place(&self) {
        let wide = self.layout.get() == Layout::Wide;
        let list = (self.width.get() - GAP - DETAIL_MIN).clamp(LIST_MIN, LIST_WIDE);
        self.left.set_size_request(if wide { list } else { -1 }, -1);
        super::approve::decision_note_below(
            &self.note,
            wide && self.width.get() - list - GAP < NOTE_BESIDE,
        );
    }

    fn refresh(&self) {
        let g = self.generation.get() + 1;
        self.generation.set(g);
        // a refresh replaces the list: a "show more" still on its way is dropped
        self.more_generation.set(self.more_generation.get() + 1);
        extra::submit(&self.ctx, KEY, g, queue::quarantine);
    }

    fn load_more(&self, offset: usize) {
        let g = self.more_generation.get() + 1;
        self.more_generation.set(g);
        extra::submit(&self.ctx, MORE, g, move |sock| {
            queue::quarantine_page(sock, offset)
        });
    }

    /// A card's own "Apagar" (narrow list): the same erase as the detail's.
    fn drop_card(&self, id: String) {
        extra::submit(&self.ctx, CARD_DROP, 0, move |sock| {
            queue::drop_held(sock, &id)
        });
    }

    fn render(&self) {
        let Some(me) = self.me.upgrade() else { return };
        widgets::clear(&self.list);
        widgets::clear(&self.center);
        let page = self.page.borrow();
        self.count.set_text(&match &*page {
            Some(Ok(p)) => crate::vault_view::group(p.total),
            _ => "—".to_owned(),
        });
        match &*page {
            None if !self.state.borrow().is_ready() => {
                self.list.append(&kit::empty_block(
                    "quarantine-off",
                    "info",
                    tr("The engine is not answering"),
                    tr("The quarantine appears when the engine is running."),
                ));
            }
            None => {
                let (sk, _) = widgets::skeleton(3);
                self.list.append(&sk);
            }
            Some(Err(e)) => {
                self.list.append(&kit::empty_block(
                    "quarantine-error",
                    "alert",
                    tr("The quarantine could not be read"),
                    &crate::explore::error_text(e),
                ));
            }
            Some(Ok(p)) if p.items.is_empty() => {
                self.list.append(&kit::empty_block(
                    "quarantine-empty",
                    "shield",
                    tr("Nothing is held"),
                    tr("Text that gives orders or imitates the system appears here, never in the memory."),
                ));
            }
            Some(Ok(_)) => {}
        }
        let (items, total): (Vec<Held>, u64) = match &*page {
            Some(Ok(p)) => (p.items.clone(), p.total),
            _ => (Vec::new(), 0),
        };
        drop(page);
        let narrow = self.layout.get() == Layout::Narrow;
        let sel = {
            let s = self.selected.borrow().clone();
            s.filter(|id| items.iter().any(|h| &h.id == id))
                .or_else(|| items.first().map(|h| h.id.clone()))
        };
        *self.selected.borrow_mut() = sel.clone();
        if narrow && !items.is_empty() {
            // the design's 480 px screen: the rule first, then one card per excerpt with its own actions
            let b = banner(
                Tone::Error,
                "alert",
                tr("Never goes to an agent"),
                tr("Text that gives orders or imitates the system is held here before being indexed. There is no “release to the agent”."),
            );
            b.set_widget_name("quarantine-rule");
            // 10 px over the first card (the list's 8 and these 2)
            b.set_margin_bottom(2);
            self.list.append(&b);
        }
        for (i, h) in items.iter().enumerate() {
            if narrow {
                self.list.append(&me.card(i, h));
            } else {
                self.list
                    .append(&me.row(i, h, sel.as_deref() == Some(h.id.as_str())));
            }
        }
        if total > items.len() as u64 {
            let foot = vbox(6);
            foot.set_margin_top(10);
            foot.append(&widgets::wrapping(
                &trf(
                    "Showing {n} of {total}.",
                    &[("n", items.len().to_string()), ("total", total.to_string())],
                ),
                &["xnote"],
            ));
            let more = button(tr("Show more"), Btn::Secondary);
            more.set_widget_name("btn-quarantine-more");
            more.set_halign(gtk::Align::Start);
            let w = Rc::downgrade(&me);
            let offset = items.len();
            more.connect_clicked(move |b| {
                if let Some(p) = w.upgrade() {
                    b.set_sensitive(false);
                    p.load_more(offset);
                }
            });
            foot.append(&more);
            self.list.append(&foot);
        }
        match items.iter().find(|h| Some(&h.id) == sel.as_ref()) {
            Some(h) => self.detail(h),
            None => {
                self.drop.set_target(None, Err(String::new()));
                self.center.append(&kit::empty_block(
                    "quarantine-detail-empty",
                    "info",
                    tr("No excerpt selected"),
                    tr("Each held excerpt shows here with its source and the reason it was held."),
                ));
            }
        }
    }

    /// Narrow: one excerpt as the design's card (reason, date, the excerpt, the source, "Ver a fonte" and "Apagar").
    fn card(self: &Rc<Self>, i: usize, h: &Held) -> gtk::Box {
        // the design's card: 11 px in (its border and 10), its rows 8 px apart
        let c = vbox(8);
        c.add_css_class("qt-card");
        c.set_widget_name(&format!("quarantine-card-{i}"));
        let top = hbox(6);
        top.append(&icon("shield", 12, &["error-fg"]));
        let t = widgets::ellipsized(&queue::held_title(&h.reason), &["qt-title"]);
        line_height(&t, 15);
        t.set_hexpand(true);
        top.append(&t);
        top.append(&label(
            &crate::dates::short(&h.created_at),
            &["xnote", "tnum"],
        ));
        c.append(&top);
        let ex = vbox(0);
        ex.add_css_class("qt-excerpt");
        // one paragraph, so its line breaks do not make it taller than its two lines
        let et = widgets::wrapping(&queue::one_paragraph(&h.excerpt), &["xmono"]);
        et.set_max_width_chars(1);
        et.set_lines(2);
        et.set_ellipsize(gtk::pango::EllipsizeMode::End);
        line_height(&et, 15);
        ex.append(&et);
        c.append(&ex);
        let src = hbox(6);
        let si = icon("doc", 11, &["muted-fg"]);
        src.append(&si);
        let sl = widgets::ellipsized(&queue::held_source(h).0, &["xnote"]);
        line_height(&sl, 13);
        src.append(&sl);
        c.append(&src);
        let acts = hbox(6);
        let see = button(tr("See the source"), Btn::Secondary);
        see.set_widget_name(&format!("btn-card-source-{i}"));
        let id = h.id.clone();
        let w = Rc::downgrade(self);
        see.connect_clicked(move |_| {
            if let Some(p) = w.upgrade() {
                *p.selected.borrow_mut() = Some(id.clone());
                p.focused.set(true);
                p.arrange();
                p.render();
            }
        });
        acts.append(&see);
        let id = h.id.clone();
        let w = Rc::downgrade(self);
        let del = two_click(tr("Delete"), tr("Delete for good?"), Btn::Flat, move || {
            if let Some(p) = w.upgrade() {
                p.drop_card(id.clone());
            }
        });
        del.set_widget_name(&format!("btn-card-drop-{i}"));
        acts.append(&del);
        acts.append(&widgets::spacer());
        acts.append(&label(tr("never goes to agents"), &["t11", "error-fg"]));
        c.append(&acts);
        c
    }

    fn row(self: &Rc<Self>, i: usize, h: &Held, on: bool) -> gtk::Button {
        let b = gtk::Button::new();
        b.add_css_class("flat");
        b.add_css_class("qt-row");
        if on {
            b.add_css_class("sel");
        }
        b.set_widget_name(&format!("quarantine-row-{i}"));
        // the design's 46 px row: a 15 px title and a 13 px line, 2 px apart, in 8 px insets
        let row = hbox(6);
        let ic = icon("shield", 12, &["error-fg"]);
        ic.set_valign(gtk::Align::Start);
        row.append(&ic);
        let col = vbox(2);
        col.set_hexpand(true);
        let top = hbox(8);
        let t = widgets::ellipsized(&queue::held_title(&h.reason), &["qt-title"]);
        line_height(&t, 15);
        top.append(&t);
        let d = label(&crate::dates::short(&h.created_at), &["xnote", "tnum"]);
        line_height(&d, 13);
        d.set_valign(gtk::Align::Start);
        top.append(&d);
        col.append(&top);
        let src = widgets::ellipsized(&queue::held_source(h).0, &["xnote"]);
        line_height(&src, 13);
        col.append(&src);
        row.append(&col);
        b.set_child(Some(&row));
        let id = h.id.clone();
        let w = Rc::downgrade(self);
        b.connect_clicked(move |_| {
            if let Some(p) = w.upgrade() {
                *p.selected.borrow_mut() = Some(id.clone());
                if p.layout.get() == Layout::Narrow {
                    p.focused.set(true);
                    p.arrange();
                }
                p.render();
            }
        });
        b
    }

    fn detail(&self, h: &Held) {
        self.drop.set_target(Some(&h.id), Ok(()));
        let top = hbox(8);
        let mut reason = Chip::new(queue::held_title(&h.reason).to_lowercase(), Tone::Error);
        reason.icon = Some("alert");
        // the chips wrap when the excerpt is narrow (a line of them would set its minimum width)
        let chips = super::review::chips_flow(&[queue::held_chip(), reason], 2);
        chips.set_hexpand(true);
        top.append(&chips);
        let det = label(
            &trf(
                "held on {date}",
                &[("date", crate::dates::short(&h.created_at))],
            ),
            &["xnote", "tnum"],
        );
        top.append(&det);
        self.center.append(&top);
        let (source, note) = queue::held_source(h);
        let title = widgets::wrapping(&queue::held_heading(h), &["title22"]);
        line_height(&title, 27);
        title.set_widget_name("quarantine-title");
        self.center.append(&title);
        let why = banner(
            Tone::Error,
            "alert",
            tr("Why it is here"),
            &queue::held_why(&h.reason),
        );
        why.set_widget_name("quarantine-why");
        self.center.append(&why);

        let (ec, eb) =
            kit::section_card("quarantine-excerpt", tr("Excerpt (only you see it)"), None);
        section(&ec, &eb, 8);
        let ex = vbox(0);
        ex.add_css_class("qt-excerpt");
        let t = widgets::wrapping(&crate::explore::shown(&h.excerpt), &["xmono"]);
        // the design's 20 px lines
        line_height(&t, 20);
        t.set_selectable(true);
        ex.append(&t);
        eb.append(&ex);
        super::approve::loose_title(&ec);
        self.center.append(&ec);

        // a note by its path in the vault (as the design's "Nota"), anything else as where it came from
        let (fc, fb) = kit::section_card("quarantine-source", tr("Source"), None);
        section(&fc, &fb, 6);
        match &note {
            Some(path) => fb.append(&parts::kv(tr("Note"), &crate::explore::shown(path))),
            None => fb.append(&parts::kv(tr("Origin"), &source)),
        }
        fb.append(&parts::kv(tr("SHA-256"), &queue::short_hash(&h.sha256)));
        fb.append(&parts::kv(
            tr("Held on"),
            &crate::dates::short(&h.created_at),
        ));
        super::approve::loose_title(&fc);
        self.center.append(&fc);

        if let Some(path) = note {
            let (rc, rb) = kit::section_card(
                "quarantine-rest",
                tr("What happened to the rest of the note"),
                None,
            );
            section(&rc, &rb, 8);
            rb.append(&widgets::wrapping(
                tr("Only this excerpt was held. The rest of the note stays in your vault and in the engine as it was read."),
                &["t12"],
            ));
            let forget = button(tr("Forget the whole note…"), Btn::Flat);
            forget.set_widget_name("btn-forget-note");
            forget.set_halign(gtk::Align::Start);
            let c = self.ctx.clone();
            // a note path is already in people's words: it is shown as it is
            forget.connect_clicked(move |_| c.forget_target(&path, ""));
            rb.append(&forget);
            super::approve::loose_title(&rc);
            self.center.append(&rc);
        }
        self.ctx.anims.fade_in(&self.center);
    }
}

/// A block of the excerpt's detail as the design: 13 px in (its border and 12), `gap` px under its title and
/// between its rows.
fn section(card: &gtk::Box, body: &gtk::Box, gap: i32) {
    card.add_css_class("qt-section");
    body.set_margin_top(gap);
    body.set_spacing(gap);
}

impl Page for QuarantinePage {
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
        let changed = self.layout.replace(l) != l;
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
        if changed {
            // rows (wide) or cards (narrow)
            self.render();
        }
    }

    fn set_state(&self, s: &EngineState) {
        let was = self.state.replace(s.clone()).is_ready();
        if s.is_ready() && !was {
            self.refresh();
        } else if !s.is_ready() && was {
            self.render();
        }
    }

    fn on_answer(&self, generation: u64, payload: Box<dyn Any + Send>) {
        if generation != self.generation.get() {
            return;
        }
        if let Some(r) = extra::take::<HeldPage>(payload) {
            *self.page.borrow_mut() = Some(r);
            self.render();
        }
    }
}
