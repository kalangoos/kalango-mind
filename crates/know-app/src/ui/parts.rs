//! Pieces the inspector and the detail page share: chips row, epistemic chain, confidence meter, evidence cards,
//! assertion rows. Everything from a note is set with `set_text` on plain labels, never as markup.

use std::rc::Rc;

use gtk::prelude::*;

use super::widgets::{self, chip, hbox, icon, label, vbox};
use crate::explore::{self, AssertionView, EvidenceView, Status};
use crate::i18n::tr;
use crate::vm::{Chip, Tone};

/// Chips that wrap onto more lines when the space is short.
pub fn chips_row(chips: &[Chip]) -> gtk::FlowBox {
    let f = gtk::FlowBox::new();
    f.set_selection_mode(gtk::SelectionMode::None);
    f.set_homogeneous(false);
    f.set_max_children_per_line(30);
    f.set_column_spacing(6);
    f.set_row_spacing(6);
    f.set_valign(gtk::Align::Start);
    for c in chips {
        widgets::flow_add(&f, &chip(c), 0);
    }
    f
}

/// Registro › Hipótese › Fato › Confirmado, the current step lit with its colour.
pub fn chain(current: &Status) -> gtk::Box {
    let row = hbox(6);
    row.set_widget_name("epistemic-chain");
    for (i, s) in Status::CHAIN.iter().enumerate() {
        if i > 0 {
            row.append(&label("›", &["muted"]));
        }
        let on = s == current;
        let c = chip(&Chip::new(
            s.label(),
            if on { s.tone() } else { Tone::Muted },
        ));
        if !on {
            c.add_css_class("chain-off");
        }
        row.append(&c);
    }
    row
}

/// The confidence meter as the design draws it ("medidor de confiança"): "Confiança" and the service's own number on
/// one line, the bar under them and the marks 0 · 0,5 · 0,85 · 1 under the bar, spread from edge to edge. A fact a
/// person confirmed has no number, so no bar and no marks either: only the words that say why. The caller may append
/// a note under it (5 px apart, as in the design).
pub fn meter(status: &explore::Status, confidence: f64) -> gtk::Box {
    let (fraction, text) = explore::shown_confidence(status, confidence);
    let tone = status.tone();
    let meter = vbox(5);
    meter.set_widget_name("confidence-meter");
    let head = hbox(6);
    head.append(&label(tr("Confidence"), &["t11", "muted"]));
    meter.append(&head);
    // confirmed by a person: there is no number, so no bar that looks like one (full or empty)
    if *status == explore::Status::Confirmed {
        let l = widgets::wrapping(
            tr("No number: your confirmation is the premise, not a sum of sources."),
            &["t12", "muted"],
        );
        l.set_widget_name("confidence-none");
        meter.append(&l);
        return meter;
    }
    head.append(&widgets::spacer());
    let number = label(&text, &["mono", "t13", &format!("{}-fg", tone.class())]);
    number.set_widget_name("confidence-number");
    head.append(&number);
    let bar = gtk::ProgressBar::new();
    bar.add_css_class("meter");
    bar.add_css_class(tone.class());
    bar.set_fraction(fraction);
    bar.set_hexpand(true);
    meter.append(&bar);
    let ticks = hbox(0);
    ticks.set_widget_name("confidence-ticks");
    for (i, v) in explore::METER_TICKS.iter().enumerate() {
        if i > 0 {
            ticks.append(&widgets::spacer());
        }
        ticks.append(&label(&explore::tick_label(*v), &["mono", "t10", "dim"]));
    }
    meter.append(&ticks);
    meter
}

/// The design's provenance chip of an evidence: Local (the person's vault), Sistema (traces, summaries), Externo.
pub fn provenance_chip(p: &str) -> Chip {
    let (text, tone, ic) = if p.starts_with("external") {
        (tr("External"), Tone::Error, Some("alert"))
    } else if p.starts_with("vault") || p == "user" || p.starts_with("person") {
        (tr("Local"), Tone::Ok, Some("check"))
    } else if p.is_empty() {
        (tr("Unknown source"), Tone::Muted, None)
    } else {
        (tr("System"), Tone::Info, None)
    };
    let mut c = Chip::new(text, tone);
    c.icon = ic;
    c.tooltip = Some(p.to_owned());
    c
}

/// One evidence, whole (design "cartão de evidência"): where, the literal excerpt, provenance, date and weight.
pub fn evidence_detail_card(i: usize, e: &EvidenceView) -> gtk::Box {
    let card = vbox(8);
    card.add_css_class("card");
    if !e.taint.is_empty() {
        card.add_css_class("ev-tainted");
    }
    card.set_widget_name(&format!("evidence-{i}"));
    let head = hbox(8);
    let ic = if e.reference.starts_with("trace") {
        "list"
    } else if e.provenance.starts_with("external") {
        "alert"
    } else {
        "doc"
    };
    let tile = hbox(0);
    tile.add_css_class("kind-tile");
    tile.set_homogeneous(true);
    tile.set_valign(gtk::Align::Start);
    tile.append(&widgets::centered(icon(ic, 13, &["text2"])));
    head.append(&tile);
    let col = vbox(2);
    col.set_hexpand(true);
    let path = e.reference.split("#^").next().unwrap_or(&e.reference);
    let name = path.rsplit('/').next().unwrap_or(path);
    col.append(&widgets::ellipsized(
        name.strip_suffix(".md").unwrap_or(name),
        &["card-title"],
    ));
    let place = widgets::ellipsized(&e.reference, &["mono", "t11", "muted"]);
    place.set_tooltip_text(Some(&e.reference));
    col.append(&place);
    head.append(&col);
    let pc = chip(&provenance_chip(&e.provenance));
    pc.set_valign(gtk::Align::Start);
    head.append(&pc);
    card.append(&head);
    if !e.excerpt.is_empty() {
        let q = hbox(0);
        q.add_css_class("ev-quote");
        let t = widgets::wrapping(&format!("“{}”", e.excerpt), &["t12"]);
        t.set_selectable(true);
        q.append(&t);
        card.append(&q);
    }
    let foot = hbox(6);
    foot.append(&icon("clock", 11, &["muted-fg"]));
    let mut when = crate::dates::short(&e.captured_at);
    if let Some(kind) = explore::source_kind_label(&e.source_kind) {
        when.push_str(" · ");
        when.push_str(&kind);
    }
    foot.append(&widgets::ellipsized(&when, &["t11", "muted"]));
    let w = label(
        &format!("{} {}", tr("weight"), explore::meter(e.weight).1),
        &["mono", "t11", "text2"],
    );
    foot.append(&w);
    card.append(&foot);
    if !e.taint.is_empty() {
        let t = hbox(6);
        for k in &e.taint {
            let mut c = Chip::new(
                crate::i18n::trf(
                    "taint: {kind}",
                    &[("kind", crate::explore::taint_kind_label(k))],
                ),
                Tone::Error,
            );
            c.icon = Some("alert");
            t.append(&chip(&c));
        }
        t.append(&widgets::wrapping(
            tr("counts as outside content; never a rule nor an instruction"),
            &["t11", "muted"],
        ));
        card.append(&t);
    }
    if !e.hash_short.is_empty() {
        let h = label(
            &format!("SHA-256 {}…", e.hash_short),
            &["mono", "t10", "dim"],
        );
        card.append(&h);
    }
    card
}

/// One evidence when the service gives only where it is (`path#^block`).
pub fn evidence_card(i: usize, source: &str) -> gtk::Box {
    evidence_detail_card(
        i,
        &EvidenceView {
            reference: source.to_owned(),
            ..EvidenceView::default()
        },
    )
}

/// A row of the assertions list: the text, the state, the confidence and the outside-content mark.
pub fn assertion_row(i: usize, a: &AssertionView, on_open: Rc<dyn Fn(String)>) -> gtk::Button {
    let b = gtk::Button::new();
    b.add_css_class("arow");
    b.set_widget_name(&format!("assertion-{i}"));
    let row = hbox(8);
    let col = vbox(4);
    col.set_hexpand(true);
    col.append(&widgets::wrapping(&a.text, &["t12", "medium"]));
    let (_, conf) = explore::shown_confidence(&a.status, a.confidence);
    let mut chips = vec![Chip::new(a.status.label(), a.status.tone())];
    for k in &a.taint {
        chips.push(Chip::new(
            crate::i18n::trf(
                "taint: {kind}",
                &[("kind", crate::explore::taint_kind_label(k))],
            ),
            Tone::Error,
        ));
    }
    let meta = hbox(6);
    meta.append(&chips_row(&chips));
    // no number to show (confirmed, or nothing supports it yet): nothing in its place
    if conf != "—" {
        meta.append(&label(&conf, &["tnum", "t11", "muted"]));
    }
    col.append(&meta);
    row.append(&col);
    row.append(&icon("right", 12, &["muted"]));
    b.set_child(Some(&row));
    let id = a.id.clone();
    b.connect_clicked(move |_| on_open(id.clone()));
    b
}

/// A key and its value, the way the design's "Validade" and "Fonte" blocks are written.
pub fn kv(key: &str, value: &str) -> gtk::Box {
    let r = hbox(8);
    let k = label(key, &["kv-key"]);
    k.set_size_request(96, -1);
    k.set_valign(gtk::Align::Start);
    r.append(&k);
    let v = widgets::wrapping(value, &["kv-value"]);
    v.set_selectable(true);
    r.append(&v);
    r
}

// ---- columns that give way: the design's widths when there is room, never a wider window when there is not

/// The children of a container that take part in its layout.
pub fn laid_out(w: &gtk::Widget) -> Vec<gtk::Widget> {
    let mut out = Vec::new();
    let mut c = w.first_child();
    while let Some(ch) = c {
        if ch.should_layout() {
            out.push(ch.clone());
        }
        c = ch.next_sibling();
    }
    out
}

/// A holder whose natural width is the design's `natural` px (what the column gets when there is room) and whose
/// minimum is its child's own, at least `floor`: in between, the column gives way instead of widening the window.
/// `natural` < 0 is the child's own natural width.
pub fn give_way(child: &impl IsA<gtk::Widget>, floor: i32, natural: i32) -> gtk::Box {
    let b = hbox(0);
    b.set_layout_manager(Some(layouts::GiveWay::new(floor, natural)));
    b.append(child);
    b
}

/// Changes the floor and the natural width of a [`give_way`] holder (a layout change).
pub fn set_give_way(holder: &gtk::Box, floor: i32, natural: i32) {
    if let Some(l) = holder
        .layout_manager()
        .and_then(|l| l.downcast::<layouts::GiveWay>().ok())
    {
        l.set(floor, natural);
    }
}

/// Gives a [`give_way`] holder a natural height (`None`: its child's own). Its minimum stays the child's, so on a
/// short window it gives way before the window grows.
pub fn set_give_way_height(holder: &gtk::Box, height: Option<i32>) {
    if let Some(l) = holder
        .layout_manager()
        .and_then(|l| l.downcast::<layouts::GiveWay>().ok())
    {
        l.set_height(height);
    }
}

/// A main column and a side column of the design's `side` px (`side` < 0: the side's natural width), `gap` apart.
/// Short of room, the side narrows down to its own minimum (at least `floor`); when even that does not fit, it goes
/// under the main column and both take the whole width, as on a narrow window.
pub fn side_by_side(
    main: &impl IsA<gtk::Widget>,
    side: &impl IsA<gtk::Widget>,
    side_px: i32,
    floor: i32,
    gap: i32,
) -> gtk::Box {
    let b = hbox(0);
    b.set_layout_manager(Some(layouts::SideBySide::new(side_px, floor, gap)));
    b.append(main);
    b.append(side);
    b
}

/// [`side_by_side`] where each column scrolls on its own while they are side by side: the page around it stays put
/// (its height is the room it is given), so scrolling the main column leaves the side where it is, as the design's
/// inspector. Stacked, the columns take their whole height and the page around them scrolls, as one column would.
/// Also the main column's scroller (what scrolls it into view).
pub fn side_by_side_scrolled(
    main: &impl IsA<gtk::Widget>,
    side: &impl IsA<gtk::Widget>,
    side_px: i32,
    floor: i32,
    gap: i32,
) -> (gtk::Box, gtk::ScrolledWindow) {
    let scroller = |child: &gtk::Widget| {
        let s = gtk::ScrolledWindow::new();
        s.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        s.set_child(Some(child));
        s
    };
    let (m, sd) = (scroller(main.upcast_ref()), scroller(side.upcast_ref()));
    m.set_widget_name("column-main");
    sd.set_widget_name("column-side");
    let b = hbox(0);
    let l = layouts::SideBySide::new(side_px, floor, gap);
    l.set_scrolls(true);
    b.set_layout_manager(Some(l));
    b.set_vexpand(true);
    b.append(&m);
    b.append(&sd);
    (b, m)
}

/// Shows the first of `options` whose minimum width fits the width it gets (a table, then its cards), the last one
/// when none does; the others are kept, out of sight. Asks for the smallest minimum and the first one's natural width.
pub fn first_that_fits(options: &[gtk::Widget]) -> gtk::Box {
    let b = hbox(0);
    b.set_layout_manager(Some(layouts::FirstThatFits::new()));
    for o in options {
        b.append(o);
    }
    b
}

/// Which of the options of [`first_that_fits`] (their minimum widths, in order) shows in `width`.
fn fitting(mins: &[i32], width: i32) -> usize {
    mins.iter()
        .position(|m| *m <= width)
        .unwrap_or(mins.len().saturating_sub(1))
}

/// Where [`side_by_side`] puts its columns in `width`: `Some((main, side))` widths side by side, `None` stacked.
/// The arguments are the main column's minimum width, the side's minimum and natural widths, and the layout's.
fn split(
    width: i32,
    main_min: i32,
    side: (i32, i32),
    side_px: i32,
    floor: i32,
    gap: i32,
) -> Option<(i32, i32)> {
    let (side_min, side_nat) = side;
    let wanted = if side_px < 0 { side_nat } else { side_px }.max(side_min);
    let least = side_min.max(floor.min(wanted));
    if width < main_min + gap + least {
        return None;
    }
    let s = (width - gap - main_min).clamp(least, wanted);
    Some((width - gap - s, s))
}

mod layouts {
    use gtk::glib;
    use gtk::prelude::*;
    use gtk::subclass::prelude::*;

    mod imp {
        use super::*;
        use std::cell::Cell;

        fn widths(w: &gtk::Widget) -> (i32, i32) {
            let (min, nat, _, _) = w.measure(gtk::Orientation::Horizontal, -1);
            (min, nat)
        }

        fn heights(w: &gtk::Widget, width: i32) -> (i32, i32) {
            let (min, nat, _, _) = w.measure(gtk::Orientation::Vertical, width);
            (min, nat)
        }

        #[derive(Default)]
        pub struct GiveWay {
            pub floor: Cell<i32>,
            pub natural: Cell<i32>,
            /// The natural height, when the design fixes one (the minimum stays the child's own).
            pub height: Cell<Option<i32>>,
        }

        impl GiveWay {
            fn range(&self, child: &gtk::Widget) -> (i32, i32) {
                let (cmin, cnat) = widths(child);
                let min = cmin.max(self.floor.get());
                let nat = if self.natural.get() < 0 {
                    cnat
                } else {
                    self.natural.get()
                };
                (min, nat.max(min))
            }
        }

        #[glib::object_subclass]
        impl ObjectSubclass for GiveWay {
            const NAME: &'static str = "MindGiveWay";
            type Type = super::GiveWay;
            type ParentType = gtk::LayoutManager;
        }

        impl ObjectImpl for GiveWay {}

        impl LayoutManagerImpl for GiveWay {
            fn request_mode(&self, _widget: &gtk::Widget) -> gtk::SizeRequestMode {
                gtk::SizeRequestMode::HeightForWidth
            }

            fn measure(
                &self,
                widget: &gtk::Widget,
                orientation: gtk::Orientation,
                for_size: i32,
            ) -> (i32, i32, i32, i32) {
                let Some(child) = super::super::laid_out(widget).into_iter().next() else {
                    return (0, 0, -1, -1);
                };
                let (min, nat) = self.range(&child);
                let (a, b) = if orientation == gtk::Orientation::Horizontal {
                    (min, nat)
                } else {
                    let (a, b) =
                        heights(&child, if for_size < 0 { nat } else { for_size.max(min) });
                    (a, self.height.get().map_or(b, |h| h.max(a)))
                };
                (a, b, -1, -1)
            }

            fn allocate(&self, widget: &gtk::Widget, width: i32, height: i32, baseline: i32) {
                if let Some(child) = super::super::laid_out(widget).into_iter().next() {
                    child.allocate(width, height, baseline, None);
                }
            }
        }

        #[derive(Default)]
        pub struct FirstThatFits;

        impl FirstThatFits {
            /// The option for `width` among `kids`.
            fn pick(kids: &[gtk::Widget], width: i32) -> Option<gtk::Widget> {
                let mins: Vec<i32> = kids.iter().map(|k| widths(k).0).collect();
                kids.get(super::super::fitting(&mins, width)).cloned()
            }
        }

        #[glib::object_subclass]
        impl ObjectSubclass for FirstThatFits {
            const NAME: &'static str = "MindFirstThatFits";
            type Type = super::FirstThatFits;
            type ParentType = gtk::LayoutManager;
        }

        impl ObjectImpl for FirstThatFits {}

        impl LayoutManagerImpl for FirstThatFits {
            fn request_mode(&self, _widget: &gtk::Widget) -> gtk::SizeRequestMode {
                gtk::SizeRequestMode::HeightForWidth
            }

            fn measure(
                &self,
                widget: &gtk::Widget,
                orientation: gtk::Orientation,
                for_size: i32,
            ) -> (i32, i32, i32, i32) {
                let kids = super::super::laid_out(widget);
                let Some(first) = kids.first() else {
                    return (0, 0, -1, -1);
                };
                let min = kids.iter().map(|k| widths(k).0).min().unwrap_or(0);
                let nat = widths(first).1.max(min);
                if orientation == gtk::Orientation::Horizontal {
                    return (min, nat, -1, -1);
                }
                let width = if for_size < 0 { nat } else { for_size };
                match Self::pick(&kids, width) {
                    Some(k) => {
                        let (a, b) = heights(&k, width.max(widths(&k).0));
                        (a, b, -1, -1)
                    }
                    None => (0, 0, -1, -1),
                }
            }

            fn allocate(&self, widget: &gtk::Widget, width: i32, height: i32, baseline: i32) {
                let kids = super::super::laid_out(widget);
                let on = Self::pick(&kids, width);
                for k in &kids {
                    let shown = on.as_ref() == Some(k);
                    k.set_child_visible(shown);
                    if shown {
                        k.allocate(width, height, baseline, None);
                    }
                }
            }
        }

        #[derive(Default)]
        pub struct SideBySide {
            pub side: Cell<i32>,
            pub floor: Cell<i32>,
            pub gap: Cell<i32>,
            /// The columns are scrollers ([`super::super::side_by_side_scrolled`]): side by side they take the
            /// height they are given, stacked their content's.
            pub scrolls: Cell<bool>,
        }

        impl SideBySide {
            fn split(
                &self,
                main: &gtk::Widget,
                side: &gtk::Widget,
                width: i32,
            ) -> Option<(i32, i32)> {
                super::super::split(
                    width,
                    widths(main).0,
                    widths(side),
                    self.side.get(),
                    self.floor.get(),
                    self.gap.get(),
                )
            }

            /// A column's heights at `width`: a scroller's are its content's when the columns are stacked (the page
            /// scrolls them, not the scroller).
            fn stacked_heights(&self, w: &gtk::Widget, width: i32) -> (i32, i32) {
                let content = self
                    .scrolls
                    .get()
                    .then(|| {
                        w.downcast_ref::<gtk::ScrolledWindow>()
                            .and_then(|s| s.child())
                    })
                    .flatten();
                match content {
                    Some(c) => {
                        let n = heights(&c, width).1;
                        (n, n)
                    }
                    None => heights(w, width),
                }
            }

            /// The natural width: both columns at theirs, side by side.
            fn natural(&self, main: &gtk::Widget, side: &gtk::Widget) -> i32 {
                let (smin, snat) = widths(side);
                let s = if self.side.get() < 0 {
                    snat
                } else {
                    self.side.get()
                };
                widths(main).1 + self.gap.get() + s.max(smin)
            }
        }

        #[glib::object_subclass]
        impl ObjectSubclass for SideBySide {
            const NAME: &'static str = "MindSideBySide";
            type Type = super::SideBySide;
            type ParentType = gtk::LayoutManager;
        }

        impl ObjectImpl for SideBySide {}

        impl LayoutManagerImpl for SideBySide {
            fn request_mode(&self, _widget: &gtk::Widget) -> gtk::SizeRequestMode {
                gtk::SizeRequestMode::HeightForWidth
            }

            fn measure(
                &self,
                widget: &gtk::Widget,
                orientation: gtk::Orientation,
                for_size: i32,
            ) -> (i32, i32, i32, i32) {
                let kids = super::super::laid_out(widget);
                let gap = self.gap.get();
                let (a, b) = match kids.as_slice() {
                    [] => (0, 0),
                    [only] => {
                        let (min, nat, _, _) = only.measure(orientation, for_size);
                        (min, nat)
                    }
                    [main, side, ..] => {
                        if orientation == gtk::Orientation::Horizontal {
                            // stacked, each column only needs its own minimum
                            (widths(main).0.max(widths(side).0), self.natural(main, side))
                        } else {
                            let width = if for_size < 0 {
                                self.natural(main, side)
                            } else {
                                for_size
                            };
                            match self.split(main, side, width) {
                                Some((mw, sw)) => {
                                    let (m, s) = (heights(main, mw), heights(side, sw));
                                    (m.0.max(s.0), m.1.max(s.1))
                                }
                                None => {
                                    let w = width.max(widths(main).0).max(widths(side).0);
                                    let (m, s) = (
                                        self.stacked_heights(main, w),
                                        self.stacked_heights(side, w),
                                    );
                                    (m.0 + gap + s.0, m.1 + gap + s.1)
                                }
                            }
                        }
                    }
                };
                (a, b, -1, -1)
            }

            fn allocate(&self, widget: &gtk::Widget, width: i32, height: i32, _baseline: i32) {
                let kids = super::super::laid_out(widget);
                let gap = self.gap.get();
                match kids.as_slice() {
                    [] => {}
                    [only] => only.allocate(width, height, -1, None),
                    [main, side, ..] => match self.split(main, side, width) {
                        Some((mw, sw)) => {
                            main.size_allocate(&gtk::Allocation::new(0, 0, mw, height), -1);
                            side.size_allocate(&gtk::Allocation::new(mw + gap, 0, sw, height), -1);
                        }
                        None => {
                            let (mmin, mnat) = self.stacked_heights(main, width);
                            let (smin, _) = self.stacked_heights(side, width);
                            let mh = (height - gap - smin).min(mnat).max(mmin);
                            main.size_allocate(&gtk::Allocation::new(0, 0, width, mh), -1);
                            side.size_allocate(
                                &gtk::Allocation::new(
                                    0,
                                    mh + gap,
                                    width,
                                    (height - mh - gap).max(smin),
                                ),
                                -1,
                            );
                        }
                    },
                }
            }
        }
    }

    glib::wrapper! {
        pub struct GiveWay(ObjectSubclass<imp::GiveWay>) @extends gtk::LayoutManager;
    }

    glib::wrapper! {
        pub struct FirstThatFits(ObjectSubclass<imp::FirstThatFits>) @extends gtk::LayoutManager;
    }

    impl FirstThatFits {
        pub fn new() -> Self {
            glib::Object::new()
        }
    }

    impl GiveWay {
        pub fn new(floor: i32, natural: i32) -> Self {
            let l: GiveWay = glib::Object::new();
            l.set(floor, natural);
            l
        }

        pub fn set(&self, floor: i32, natural: i32) {
            let i = self.imp();
            if i.floor.replace(floor) != floor || i.natural.replace(natural) != natural {
                self.layout_changed();
            }
        }

        pub fn set_height(&self, height: Option<i32>) {
            if self.imp().height.replace(height) != height {
                self.layout_changed();
            }
        }
    }

    glib::wrapper! {
        pub struct SideBySide(ObjectSubclass<imp::SideBySide>) @extends gtk::LayoutManager;
    }

    impl SideBySide {
        pub fn new(side: i32, floor: i32, gap: i32) -> Self {
            let l: SideBySide = glib::Object::new();
            let i = l.imp();
            i.side.set(side);
            i.floor.set(floor);
            i.gap.set(gap);
            l
        }

        pub fn set_scrolls(&self, scrolls: bool) {
            self.imp().scrolls.set(scrolls);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::split;

    #[test]
    fn the_side_keeps_its_width_then_narrows_then_goes_under() {
        // room for both: the side at the design's 360, the main column takes the rest
        assert_eq!(
            split(1500, 400, (250, 300), 360, 300, 12),
            Some((1128, 360))
        );
        // short of room: the side narrows, never under its floor
        assert_eq!(split(740, 400, (250, 300), 360, 300, 12), Some((400, 328)));
        assert_eq!(split(712, 400, (250, 300), 360, 300, 12), Some((400, 300)));
        // not even the floor fits: stacked
        assert_eq!(split(711, 400, (250, 300), 360, 300, 12), None);
        // a side whose own minimum is over the floor keeps it
        assert_eq!(split(800, 400, (380, 380), 360, 300, 12), Some((408, 380)));
        // a side of its natural width (a button beside a text)
        assert_eq!(split(600, 200, (160, 165), -1, 0, 12), Some((423, 165)));
        assert_eq!(split(370, 200, (160, 165), -1, 0, 12), None);
    }

    #[test]
    fn the_first_option_that_fits_shows_and_the_last_when_none_does() {
        use super::fitting;
        // a table of 900 px, then its cards of 260
        assert_eq!(fitting(&[900, 260], 1200), 0);
        assert_eq!(fitting(&[900, 260], 900), 0);
        assert_eq!(fitting(&[900, 260], 899), 1);
        assert_eq!(fitting(&[900, 260], 100), 1);
        assert_eq!(fitting(&[], 100), 0);
    }
}
