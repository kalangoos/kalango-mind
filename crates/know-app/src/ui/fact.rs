//! One fact on a page: "Linha do tempo de um fato" and "Por que você acredita nisso?" (docs/TELAS.md §3.1 items 5
//! and 3). Both read the assertion the person came from (`Ctx::fact`) with `show`, and draw what it carries:
//!
//! - **Timeline**: world time and record time on one axis (bars and the "today" line), what was true and what the
//!   engine believed at a date, and the versions (`versoes`). Who changed each version waits for T2.
//! - **Why**: the belief, its evidence as steps (the source first), what weighed on the confidence (the service's
//!   own account), and the decisions. The highlighted path in the graph comes with the graph; "what would change
//!   the account" waits for W2.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::prelude::*;

use super::approve::{Act, Approve};
use super::extra::{self, Page};
use super::forget::banner;
use super::kit;
use super::parts;
use super::widgets::{self, button, chip, detach, hbox, label, line_height, vbox, Kind as Btn};
use super::{Ctx, Layout, Section};
use crate::api::ApiError;
use crate::explore::{self, AccountSource, AssertionView};
use crate::fact_view::{self as view, Bar, Lanes};
use crate::i18n::{tr, trf};
use crate::vm::{Chip, EngineState, Tone};

pub const CSS: &str = r#"
.tl-axis { color: @k_border; }
.tl-tick { font-size: 10px; color: @k_dim; }
.tl-bar { border-radius: 4px; padding: 0 8px; min-height: 26px; background: @k_surface2; }
.tl-bar label { font-size: 11px; }
.tl-bar.ok { background: alpha(@k_teal, 0.85); }
.tl-bar.ok label { color: @k_bg; }
.tl-bar.info, .tl-bar.accent { background: alpha(@k_accent, 0.85); }
.tl-bar.info label, .tl-bar.accent label { color: @k_bg; }
.tl-bar.warn { background: none; border: 1px dashed @k_gold; }
.tl-bar.warn label { color: @k_gold; }
.tl-bar.ended { background: none; border: 1px dashed @k_border; }
.tl-bar.ended label { color: @k_muted; }
.tl-bar.error { background: none; border: 1px dashed @k_coral; }
.tl-bar.error label { color: @k_coral; }
.tl-today { background: @k_gold; min-width: 2px; }
.tl-today-chip { background: @k_gold; color: @k_bg; border-radius: 4px; padding: 0 6px; font-size: 10px; font-weight: 600; }
.tl-row { padding: 8px 12px; border-bottom: 1px solid @k_border; }
.tl-row.current { background: @k_raised; }
.why-q { background: @k_surface2; border-radius: 6px; min-width: 32px; min-height: 32px; }
.why-step { background: @k_accent; color: @k_bg; border-radius: 9px; min-width: 18px; min-height: 18px; font-size: 10px; font-weight: 700; }
.ev-quote { background: @k_bg; border: 1px solid @k_border; border-radius: 4px; padding: 8px 10px; }
.card.ev-tainted { border-color: alpha(@k_coral, 0.7); }
.card.ev-tainted .ev-quote { border-color: @k_coral; }
"#;

/// Which of the two pages this is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Which {
    Timeline,
    Why,
}

impl Which {
    pub fn key(self) -> &'static str {
        match self {
            Which::Timeline => "timeline",
            Which::Why => "why",
        }
    }
}

enum Loaded {
    Nothing,
    Loading,
    Fact(Box<AssertionView>),
    Failed(String),
}

pub struct FactPage {
    me: std::rc::Weak<FactPage>,
    which: Which,
    root: gtk::Box,
    body: gtk::Box,
    ctx: Rc<Ctx>,
    layout: Cell<Layout>,
    loaded: RefCell<Loaded>,
    shown: RefCell<Option<String>>,
    only_today: Cell<bool>,
    /// The date picked on the axis (seconds), or today.
    cursor: Cell<Option<i64>>,
    state: RefCell<EngineState>,
    generation: Cell<u64>,
    approve: Rc<Approve>,
    wrong: Rc<Act>,
}

impl FactPage {
    pub fn build(ctx: Rc<Ctx>, which: Which) -> Rc<dyn Page> {
        let root = vbox(0);
        root.set_hexpand(true);
        root.set_vexpand(true);
        root.set_widget_name(which.key());
        let body = vbox(12);
        body.set_margin_start(8);
        body.set_margin_end(8);
        body.set_margin_top(8);
        body.set_margin_bottom(10);
        let scroll = gtk::ScrolledWindow::new();
        scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scroll.set_hexpand(true);
        scroll.set_vexpand(true);
        scroll.set_child(Some(&body));
        root.append(&scroll);
        let approve = Approve::new(ctx.clone(), "why-approve", tr("Approve"));
        let wrong = Act::new(
            ctx.clone(),
            "why-wrong",
            tr("It is wrong"),
            tr("Reject for good?"),
            Btn::Secondary,
            crate::queue::reject,
        );
        wrong.button.set_widget_name("btn-wrong");
        let page = Rc::new_cyclic(|me| FactPage {
            me: me.clone(),
            which,
            root,
            body,
            ctx,
            layout: Cell::new(Layout::Wide),
            loaded: RefCell::new(Loaded::Nothing),
            shown: RefCell::new(None),
            only_today: Cell::new(false),
            cursor: Cell::new(None),
            state: RefCell::new(EngineState::Starting),
            generation: Cell::new(0),
            approve,
            wrong,
        });
        let w = Rc::downgrade(&page);
        page.approve.on_confirmed(move |_| {
            if let Some(p) = w.upgrade() {
                p.load(true);
                p.ctx.refresh();
            }
        });
        let w = Rc::downgrade(&page);
        page.wrong.on_done(move |r| {
            if let Some(p) = w.upgrade() {
                match r {
                    Ok(()) => {
                        p.ctx
                            .toast(tr("Rejected: nothing was confirmed."), Tone::Ok);
                        p.load(true);
                        p.ctx.refresh();
                    }
                    Err(e) => p.ctx.toast(&explore::error_text(&e), Tone::Error),
                }
            }
        });
        page.render();
        page
    }

    /// Asks `show` for the fact in `Ctx::fact` (again when `force`).
    fn load(&self, force: bool) {
        let want = self.ctx.fact.borrow().clone();
        if !force
            && want == *self.shown.borrow()
            && matches!(&*self.loaded.borrow(), Loaded::Fact(_))
        {
            return;
        }
        if want != *self.shown.borrow() {
            self.cursor.set(None);
        }
        *self.shown.borrow_mut() = want.clone();
        let Some(id) = want else {
            *self.loaded.borrow_mut() = Loaded::Nothing;
            self.render();
            return;
        };
        if !self.state.borrow().is_ready() {
            return;
        }
        *self.loaded.borrow_mut() = Loaded::Loading;
        self.render();
        let g = self.generation.get() + 1;
        self.generation.set(g);
        extra::submit(&self.ctx, self.which.key(), g, move |sock| {
            let v: serde_json::Value =
                crate::service::call_json(sock, &["show", "--", &id], crate::daemon::timeout())?;
            explore::parse_fact(&v).map_err(ApiError::Broken)
        });
    }

    fn render(&self) {
        widgets::clear(&self.body);
        match &*self.loaded.borrow() {
            Loaded::Nothing => self.body.append(&self.nothing()),
            Loaded::Loading => {
                let (sk, _) = widgets::skeleton(4);
                self.body.append(&sk);
            }
            Loaded::Failed(m) => self.body.append(&banner(
                Tone::Error,
                "alert",
                tr("Could not open this fact"),
                m,
            )),
            Loaded::Fact(a) => match self.which {
                Which::Timeline => self.timeline(a),
                Which::Why => self.why(a),
            },
        }
    }

    fn nothing(&self) -> gtk::Box {
        let b = vbox(12);
        let (title, sub) = match self.which {
            Which::Timeline => (
                tr("Timeline of a fact"),
                tr("Changing a fact does not erase the old one: it ends and stays in the history."),
            ),
            Which::Why => (
                tr("Why do you believe this?"),
                tr("The path the engine followed to this belief, one step at a time."),
            ),
        };
        let (head, _, _) = kit::page_header(title, sub);
        b.append(&head);
        let e = kit::empty_block(
            &format!("{}-empty", self.which.key()),
            if self.which == Which::Timeline { "clock" } else { "graph" },
            tr("No fact chosen"),
            tr("Open a fact in the Explorer and choose “Open the timeline” or “Why do you believe this?”."),
        );
        b.append(&e);
        let go = button(tr("Open the Explorer"), Btn::Secondary);
        go.set_widget_name("btn-open-explorer");
        go.set_halign(gtk::Align::Start);
        let c = self.ctx.clone();
        go.connect_clicked(move |_| c.go(Section::Explorer));
        b.append(&go);
        b
    }

    // ---- timeline

    fn timeline(&self, a: &AssertionView) {
        let narrow = self.layout.get() == Layout::Narrow;
        // narrow: the controls go under the title (the design's 480 px screen)
        let head = if narrow { vbox(10) } else { hbox(12) };
        let (h, _, _) = kit::page_header(tr("Timeline of a fact"), &{
            let v = [
                ("text", a.text.clone()),
                ("n", a.versions.len().to_string()),
            ];
            if a.versions.len() == 1 {
                trf("{text} · {n} version. Changing a fact does not erase the old one: it ends and stays in the history.", &v)
            } else {
                trf("{text} · {n} versions. Changing a fact does not erase the old one: it ends and stays in the history.", &v)
            }
        });
        h.set_hexpand(true);
        head.append(&h);
        let me = self.me.clone();
        let (seg, toggles) = widgets::segmented(&[tr("All"), tr("Only valid today")], move |i| {
            if let Some(p) = me.upgrade() {
                p.only_today.set(i == 1);
                p.render();
            }
        });
        if self.only_today.get() {
            toggles[1].set_active(true);
        }
        seg.set_valign(gtk::Align::Start);
        let open = button(tr("Open detail"), Btn::Secondary);
        open.set_widget_name("btn-open-detail");
        open.set_valign(gtk::Align::Start);
        let c = self.ctx.clone();
        let id = a.id.clone();
        open.connect_clicked(move |_| c.open_detail(&id));
        let controls = hbox(12);
        controls.append(&seg);
        controls.append(&open);
        controls.set_halign(gtk::Align::Start);
        head.append(&controls);
        self.body.append(&head);

        let now = gtk::glib::DateTime::now_utc()
            .map(|d| d.to_unix())
            .unwrap_or_default();
        let lanes = view::lanes(a, now);
        let picked = self.cursor.get();
        let at = picked.unwrap_or(now);
        let (lc, lb) = kit::section_card("timeline-lanes", tr("World time and record time"), None);
        let mark = match picked {
            Some(t) => trf("on {date}", &[("date", crate::dates::month_of(t))]),
            None => tr("today").to_owned(),
        };
        let me = self.me.clone();
        let pick: Rc<dyn Fn(i64)> = Rc::new(move |t| {
            if let Some(p) = me.upgrade() {
                p.cursor.set(Some(t));
                p.render();
            }
        });
        lb.append(&lanes_widget(
            &lanes,
            self.only_today.get(),
            lanes.at(at),
            &mark,
            Some(pick),
        ));
        lb.append(&widgets::wrapping(
            tr("Click the axis to ask about another date."),
            &["xnote"],
        ));
        self.body.append(&lc);

        // what was true / what was believed, at the picked date (today by default)
        let (world, believed) = view::at(a, at);
        let dated_world = a
            .validity
            .as_ref()
            .is_some_and(|v| v.world_from.is_some() || v.world_to.is_some());
        let world = world.unwrap_or_else(|| {
            if dated_world {
                tr("Not true at that date, by the current version.").to_owned()
            } else {
                tr("The service does not say when it was true in the world (T1).").to_owned()
            }
        });
        let believed = believed
            .unwrap_or_else(|| tr("Nothing about it was recorded at that date.").to_owned());
        let (q_world, q_record, n_world, n_record) = match picked {
            None => (
                tr("What is true today?").to_owned(),
                tr("What does the system believe today?").to_owned(),
                tr("By the current version. World time.").to_owned(),
                tr("What is recorded now. Record time.").to_owned(),
            ),
            Some(t) => {
                let d = [("date", crate::dates::month_of(t))];
                (
                    trf("What was true on {date}?", &d),
                    trf("What did the system believe on {date}?", &d),
                    tr("By the current version. World time.").to_owned(),
                    tr("What was recorded then. Record time.").to_owned(),
                )
            }
        };
        let q = widgets::flow(300, 10);
        q.set_max_children_per_line(2);
        for (name, title, value, note) in [
            (
                "timeline-q-world",
                q_world.as_str(),
                world,
                n_world.as_str(),
            ),
            (
                "timeline-q-record",
                q_record.as_str(),
                believed,
                n_record.as_str(),
            ),
        ] {
            let (c, b) = kit::section_card(name, title, None);
            c.set_hexpand(true);
            let v = widgets::wrapping(&value, &["t13", "semibold"]);
            v.set_widget_name(&format!("{name}-value"));
            b.append(&v);
            b.append(&widgets::wrapping(note, &["xnote"]));
            widgets::flow_add(&q, &c, 300);
        }
        self.body.append(&q);

        // the versions
        let (vc, vb) = kit::section_card("timeline-versions", tr("Versions"), None);
        vb.set_spacing(0);
        let th = hbox(8);
        th.add_css_class("tl-row");
        for (t, w) in [
            (tr("Version"), 50),
            (tr("Value"), -1),
            (tr("World time"), 180),
            (tr("Record time"), 200),
            (tr("State"), 130),
            (tr("Who changed it and why"), 220),
        ] {
            let l = widgets::ellipsized(t, &["sh-th"]);
            if w > 0 {
                l.set_hexpand(false);
                l.set_size_request(w, -1);
            }
            th.append(&l);
        }
        if !narrow {
            vb.append(&th);
        }
        let n = a.versions.len();
        let mut shown = 0;
        for (i, v) in a.versions.iter().enumerate() {
            if self.only_today.get() && !view::holds_today(v) {
                continue;
            }
            shown += 1;
            // the service dates the world only for the fact as a whole (T1): the current version carries it
            let world = match (view::version_state(v), &a.validity) {
                (view::VersionState::Current, Some(w))
                    if w.world_from.is_some() || w.world_to.is_some() =>
                {
                    view::span(w.world_from.as_deref(), w.world_to.as_deref())
                }
                _ => "—".to_owned(),
            };
            if narrow {
                // one card per version (the design's 480 px screen): value and state, then the two times
                let c = vbox(6);
                c.add_css_class("tl-row");
                if view::version_state(v) == view::VersionState::Current {
                    c.add_css_class("current");
                }
                c.set_widget_name(&format!("version-{i}"));
                let top = hbox(8);
                top.append(&label(&format!("v{}", i + 1), &["t12", "tnum", "muted"]));
                let val = widgets::wrapping(&v.text, &["t12", "semibold"]);
                top.append(&val);
                let (t, tone) = view::version_label(v);
                top.append(&chip(&Chip::new(t, tone)));
                c.append(&top);
                c.append(&parts::kv(tr("World"), &world));
                c.append(&parts::kv(
                    tr("Record"),
                    &view::span(Some(&v.from), v.to.as_deref()),
                ));
                c.append(&widgets::wrapping(&view_reason(v), &["xnote"]));
                vb.append(&c);
                continue;
            }
            let r = hbox(8);
            r.add_css_class("tl-row");
            if view::version_state(v) == view::VersionState::Current {
                r.add_css_class("current");
            }
            r.set_widget_name(&format!("version-{i}"));
            let num = label(&format!("v{}", i + 1), &["t12", "tnum"]);
            num.set_size_request(50, -1);
            r.append(&num);
            let val = widgets::wrapping(&v.text, &["t12"]);
            r.append(&val);
            let wl = widgets::wrapping(&world, &["t12", "tnum"]);
            wl.set_hexpand(false);
            wl.set_size_request(180, -1);
            r.append(&wl);
            let rec = widgets::wrapping(
                &view::span(Some(&v.from), v.to.as_deref()),
                &["t12", "tnum"],
            );
            rec.set_hexpand(false);
            rec.set_size_request(200, -1);
            r.append(&rec);
            let (t, tone) = view::version_label(v);
            let sc = hbox(0);
            sc.set_size_request(130, -1);
            sc.append(&chip(&Chip::new(t, tone)));
            r.append(&sc);
            let who = widgets::wrapping(&view_reason(v), &["t12", "muted"]);
            who.set_hexpand(false);
            who.set_size_request(220, -1);
            r.append(&who);
            vb.append(&r);
        }
        if shown == 0 {
            vb.append(&kit::empty_block(
                "versions-empty",
                "info",
                tr("No version holds today"),
                tr("Every version of this fact ended."),
            ));
        }
        vb.append(&widgets::wrapping(
            &if n == 1 {
                tr("1 version in the chain. Who changed it is not reported by the service yet (T2).").to_owned()
            } else {
                trf("{n} versions in the chain. Who changed each one is not reported by the service yet (T2).", &[("n", n.to_string())])
            },
            &["xnote"],
        ));
        self.body.append(&vc);
        self.ctx.anims.fade_in(&self.body);
    }

    // ---- why

    fn why(&self, a: &AssertionView) {
        let narrow = self.layout.get() == Layout::Narrow;
        let head = hbox(12);
        head.add_css_class("xcard");
        head.set_widget_name("why-head");
        let q = hbox(0);
        q.add_css_class("why-q");
        q.set_homogeneous(true);
        q.set_valign(gtk::Align::Start);
        q.set_halign(gtk::Align::Start);
        q.append(&widgets::centered(label(
            "?",
            &["t13", "semibold", "muted"],
        )));
        head.append(&q);
        let col = vbox(6);
        col.set_hexpand(true);
        col.append(&kit::caps(tr("Why do you believe this?")));
        let t = widgets::wrapping(&a.text, &["xtitle"]);
        t.set_widget_name("why-title");
        line_height(&t, 26);
        col.append(&t);
        col.append(&widgets::wrapping(&view::why_text(a), &["t12", "muted"]));
        let chips = hbox(8);
        chips.append(&chip(&Chip::new(a.status.label(), a.status.tone())));
        chips.append(&label(
            &explore::shown_confidence(&a.status, a.confidence).1,
            &["mono", "t12", "warn-fg"],
        ));
        let line = widgets::wrapping(&format!("· {}", view::why_line(a)), &["xnote"]);
        chips.append(&line);
        col.append(&chips);
        head.append(&col);
        let back = button(tr("Back to the Explorer"), Btn::Flat);
        back.set_widget_name("btn-back");
        back.set_valign(gtk::Align::End);
        let c = self.ctx.clone();
        back.connect_clicked(move |_| c.go(Section::Explorer));
        if narrow {
            back.set_halign(gtk::Align::Start);
            col.append(&back);
        } else {
            head.append(&back);
        }

        let columns = if narrow { vbox(12) } else { hbox(12) };
        let main = vbox(12);
        main.set_hexpand(true);
        main.append(&head);

        // the highlighted path in the graph: the graph comes in a later version of the window
        let (gc, gb) = kit::section_card(
            "why-graph",
            tr("The path in the graph"),
            Some(kit::soon_chip(tr(
                "The graph comes in a later version of this window.",
            ))),
        );
        gb.append(&widgets::wrapping(
            tr("The steps below are the same path, in order: the source first, the belief last."),
            &["xnote"],
        ));
        main.append(&gc);

        // the steps: each piece of evidence leads to the belief (the source first)
        let (sc, sb) = kit::section_card("why-steps", tr("The path, one step at a time"), None);
        if a.evidence_detail.is_empty() && !a.relations.iter().any(|r| r.kind == "deriva_de") {
            sb.append(&kit::empty_block(
                "why-no-steps",
                "info",
                tr("No evidence behind it"),
                match a.status {
                    explore::Status::Confirmed => tr("You confirmed it yourself: your action is the premise."),
                    _ => tr("The service has no evidence for this belief. It came from a request, not from a source."),
                },
            ));
        }
        let steps = widgets::flow(280, 10);
        let mut n = 0;
        for e in &a.evidence_detail {
            n += 1;
            let card = vbox(8);
            let top = hbox(8);
            let num = label(&n.to_string(), &["why-step"]);
            num.set_xalign(0.5);
            num.set_valign(gtk::Align::Start);
            top.append(&num);
            top.append(&widgets::wrapping(
                &trf("{source} → this belief", &[("source", e.reference.clone())]),
                &["t12", "semibold"],
            ));
            card.append(&top);
            card.append(&parts::evidence_detail_card(n - 1, e));
            widgets::flow_add(&steps, &card, 280);
        }
        for r in a.relations.iter().filter(|r| r.kind == "deriva_de") {
            n += 1;
            let card = vbox(8);
            card.add_css_class("card");
            let top = hbox(8);
            let num = label(&n.to_string(), &["why-step"]);
            num.set_xalign(0.5);
            top.append(&num);
            top.append(&widgets::wrapping(
                &trf(
                    "derives from {node}",
                    &[("node", view::node_name(&r.target))],
                ),
                &["t12", "semibold"],
            ));
            card.append(&top);
            if let Some(t) = &r.text {
                card.append(&widgets::wrapping(t, &["t12"]));
            }
            widgets::flow_add(&steps, &card, 280);
        }
        sb.append(&steps);
        main.append(&sc);

        // the side: what weighed, what would change, the decisions
        let side = vbox(12);
        side.set_size_request(if narrow { -1 } else { 360 }, -1);
        side.set_hexpand(narrow);
        let (wc, wb) = kit::section_card("why-weighed", tr("What weighed on the confidence"), None);
        match &a.account {
            Some(_) if a.status == explore::Status::Confirmed => wb.append(&widgets::wrapping(
                tr("Confirmed by you: your action is the premise, not a sum of sources. It has no number."),
                &["t12"],
            )),
            Some(acc) => {
                for s in &acc.sources {
                    wb.append(&account_row(s));
                }
                if acc.sources.is_empty() {
                    wb.append(&widgets::wrapping(
                        tr("No source with a weight."),
                        &["xnote"],
                    ));
                }
                let total = hbox(8);
                let f = label(&view::product_text(acc), &["mono", "t11", "muted"]);
                f.set_hexpand(true);
                total.append(&f);
                total.append(&label(
                    &explore::meter(acc.value).1,
                    &["mono", "t13", "semibold", "warn-fg"],
                ));
                wb.append(&total);
                let formula = widgets::wrapping(&acc.formula, &["xnote"]);
                formula.set_selectable(true);
                wb.append(&formula);
            }
            None => wb.append(&widgets::wrapping(
                tr("The service did not send the account."),
                &["xnote"],
            )),
        }
        side.append(&wc);
        let (mc, mb) = kit::section_card(
            "why-would",
            tr("What would change the account"),
            Some(kit::soon_chip(tr(
                "The service does not compute scenarios yet (W2).",
            ))),
        );
        mb.append(&widgets::wrapping(tr("New evidence, a contradiction or your confirmation change the number; the scenarios appear here when the service computes them."), &["xnote"]));
        side.append(&mc);

        let (ac, ab) = kit::section_card("why-actions", tr("This fact"), None);
        let allowed = if a.can_confirm {
            Ok(())
        } else if a.status == explore::Status::Confirmed {
            Err(tr("Already confirmed.").to_owned())
        } else if !a.taint.is_empty() {
            Err(tr("Content from outside is never confirmed.").to_owned())
        } else {
            Err(tr("Only a fact you asked to remember is confirmed here; the rest goes through the review queue.").to_owned())
        };
        self.approve
            .set_review(a.review.as_deref(), allowed.clone());
        detach(&self.approve.button);
        detach(&self.approve.status);
        detach(&self.wrong.button);
        self.approve.button.set_hexpand(true);
        ab.append(&self.approve.button);
        if let Err(why) = &allowed {
            ab.append(&widgets::wrapping(why, &["xnote"]));
        }
        ab.append(&self.approve.status);
        let two = hbox(8);
        two.set_homogeneous(true);
        let keep = button(tr("Keep hypothesis"), Btn::Secondary);
        keep.set_sensitive(false);
        keep.set_tooltip_text(Some(tr(
            "Not available yet: the service has no “keep as hypothesis” (R3).",
        )));
        two.append(&keep);
        two.append(&self.wrong.button);
        let wrong_ok = match &a.review {
            Some(_) if a.status != explore::Status::Confirmed => Ok(()),
            _ => Err(
                tr("Not available yet: the service rejects only what waits in the queue.")
                    .to_owned(),
            ),
        };
        self.wrong.set_target(a.review.as_deref(), wrong_ok);
        ab.append(&two);
        let queue = button(tr("Open the review queue"), Btn::Flat);
        queue.set_widget_name("btn-open-review");
        queue.set_halign(gtk::Align::Start);
        let c = self.ctx.clone();
        queue.connect_clicked(move |_| c.go(Section::Review));
        ab.append(&queue);
        side.append(&ac);

        columns.append(&main);
        if narrow {
            columns.append(&side);
        } else {
            // at most 360 px: the wrapping lines of the side must not take the width of the path
            columns.append(&super::clamp::Clamp::new(360, &side));
        }
        self.body.append(&columns);
        self.ctx.anims.fade_in(&self.body);
    }
}

fn view_reason(v: &explore::VersionView) -> String {
    match view::version_state(v) {
        view::VersionState::Current => tr("the version in force").into(),
        view::VersionState::Replaced => tr("replaced by a newer version").into(),
        view::VersionState::Retracted => tr("retracted: it left what holds today").into(),
        view::VersionState::Newer => tr("the version that replaced this one").into(),
    }
}

/// One source of the account: its name, `prior × suporte × decaimento`, the weight and its bar.
pub fn account_row(s: &AccountSource) -> gtk::Box {
    let b = vbox(4);
    b.set_widget_name("account-row");
    let top = hbox(8);
    let path = s.reference.split("#^").next().unwrap_or(&s.reference);
    let name = path.rsplit('/').next().unwrap_or(path);
    let n = widgets::ellipsized(name.strip_suffix(".md").unwrap_or(name), &["t12"]);
    n.set_tooltip_text(Some(&s.reference));
    top.append(&n);
    top.append(&label(
        &explore::meter(s.weight).1,
        &["mono", "t12", "semibold"],
    ));
    b.append(&top);
    b.append(&label(
        &format!(
            "{} × {} × {}",
            explore::meter(s.prior).1,
            explore::meter(s.support).1,
            explore::meter(s.decay).1
        ),
        &["mono", "t11", "muted"],
    ));
    let bar = gtk::ProgressBar::new();
    bar.add_css_class("meter");
    bar.add_css_class("accent");
    bar.set_fraction(s.weight.clamp(0.0, 1.0));
    b.append(&bar);
    b
}

/// The two lanes on one axis: ticks, bars as widgets with the design's colours, and the gold line at `mark` (today,
/// or the date picked) with its chip. A click on the axis calls `pick` with the time under the pointer.
pub fn lanes_widget(
    l: &Lanes,
    only_today: bool,
    mark: f64,
    mark_text: &str,
    pick: Option<Rc<dyn Fn(i64)>>,
) -> gtk::Box {
    let b = vbox(6);
    b.set_widget_name("timeline-axis");
    let fixed = gtk::Fixed::new();
    fixed.set_hexpand(true);
    let height = 200;
    fixed.set_size_request(-1, height);
    let area = gtk::DrawingArea::new();
    area.set_hexpand(true);
    area.set_content_height(height);
    area.add_css_class("tl-axis");
    let overlay = gtk::Overlay::new();
    overlay.set_child(Some(&area));
    overlay.add_overlay(&fixed);
    b.append(&overlay);

    // the children, placed when the width is known
    let mut items: Vec<(gtk::Widget, f64, f64, i32, i32)> = Vec::new(); // widget, start, end (fractions), y, h
    for (f, t) in &l.ticks {
        let tl = label(t, &["tl-tick"]);
        items.push((tl.upcast(), *f, -1.0, 0, 14));
    }
    items.push((
        label(tr("WORLD TIME · when it was true"), &["sh-lane"]).upcast(),
        0.0,
        -1.0,
        22,
        14,
    ));
    let bars = |list: &[Bar], y: i32, items: &mut Vec<(gtk::Widget, f64, f64, i32, i32)>| {
        for (i, bar) in list.iter().enumerate() {
            if only_today && bar.ended {
                continue;
            }
            let w = hbox(0);
            w.add_css_class("tl-bar");
            w.add_css_class(if bar.ended && bar.tone == Tone::Muted {
                "ended"
            } else {
                bar.tone.class()
            });
            let t = widgets::ellipsized(&bar.text, &[]);
            t.set_tooltip_text(Some(&bar.text));
            w.append(&t);
            items.push((w.upcast(), bar.start, bar.end, y + (i as i32 % 2) * 30, 26));
        }
    };
    bars(&l.world, 40, &mut items);
    items.push((
        label(tr("RECORD TIME · what the engine believed"), &["sh-lane"]).upcast(),
        0.0,
        -1.0,
        104,
        14,
    ));
    bars(&l.record, 122, &mut items);
    let today = hbox(0);
    today.add_css_class("tl-today");
    items.push((today.upcast(), mark, -2.0, 16, 160));
    let chip = label(mark_text, &["tl-today-chip"]);
    items.push((chip.upcast(), mark, -3.0, 178, 16));
    for (w, ..) in &items {
        fixed.put(w, 0.0, 0.0);
    }
    let ticks: Vec<f64> = l.ticks.iter().map(|(f, _)| *f).collect();
    area.set_draw_func(move |a, cr, w, h| {
        let c = a.color();
        cr.set_source_rgba(
            f64::from(c.red()),
            f64::from(c.green()),
            f64::from(c.blue()),
            f64::from(c.alpha()),
        );
        cr.set_line_width(1.0);
        for f in &ticks {
            let x = (f * f64::from(w)).round() + 0.5;
            cr.move_to(x, 16.0);
            cr.line_to(x, f64::from(h));
        }
        let _ = cr.stroke();
    });
    if let Some(pick) = pick {
        let axis = l.clone();
        let click = gtk::GestureClick::new();
        let a = area.clone();
        click.connect_released(move |_, _, x, _| {
            let w = f64::from(a.width().max(1));
            let f = x / w;
            pick(axis.time(f));
        });
        overlay.add_controller(click);
        overlay.set_cursor_from_name(Some("pointer"));
    }
    let placed = Rc::new(Cell::new(-1));
    area.connect_resize(move |_, w, _| {
        if placed.get() == w {
            return;
        }
        placed.set(w);
        let items: Vec<(gtk::Widget, f64, f64, i32, i32)> = items.clone();
        let fixed = fixed.clone();
        // move the children after this allocation, never inside it
        gtk::glib::idle_add_local_once(move || {
            let wf = f64::from(w);
            for (child, start, end, y, h) in &items {
                let x = (start * wf).round();
                if *end >= 0.0 {
                    let width = ((end - start) * wf).round().max(8.0);
                    child.set_size_request(width as i32, *h);
                    fixed.move_(child, x, f64::from(*y));
                } else if *end == -2.0 {
                    child.set_size_request(2, *h);
                    fixed.move_(child, x - 1.0, f64::from(*y));
                } else if *end == -3.0 {
                    fixed.move_(child, (x - 18.0).min(wf - 80.0).max(0.0), f64::from(*y));
                } else {
                    fixed.move_(child, (x + 4.0).min(wf - 40.0).max(0.0), f64::from(*y));
                }
            }
        });
    });
    b
}

impl Page for FactPage {
    fn root(&self) -> gtk::Widget {
        self.root.clone().upcast()
    }

    fn show(&self) {
        self.ctx.anims.fade_in(&self.root);
        self.load(false);
    }

    fn set_layout(&self, l: Layout) {
        if self.layout.get() != l {
            self.layout.set(l);
            if matches!(&*self.loaded.borrow(), Loaded::Fact(_)) {
                self.render();
            }
        }
    }

    fn set_state(&self, s: &EngineState) {
        let was = self.state.replace(s.clone()).is_ready();
        if s.is_ready() && !was {
            self.load(true);
        }
    }

    fn on_answer(&self, generation: u64, payload: Box<dyn Any + Send>) {
        if generation != self.generation.get() {
            return;
        }
        if let Some(r) = extra::take::<AssertionView>(payload) {
            *self.loaded.borrow_mut() = match r {
                Ok(a) => Loaded::Fact(Box::new(a)),
                Err(e) => Loaded::Failed(explore::error_text(&e)),
            };
            self.render();
        }
    }
}
