//! Builders the screens of the second slice share: the page frame (scroll, clamp, header), section titles, metric
//! tiles, switch rows, the "not available yet" markers and the honest empty state. Measures are the Design System
//! frames' (see `testes/design/*.json`); colours come only from the tokens.

use gtk::prelude::*;

use super::clamp::Clamp;
use super::widgets::{self, chip, hbox, icon, label, line_height, vbox};
use crate::i18n::tr;
use crate::vm::{Chip, Tone};

/// Rules of these builders (appended to the shared rules, see `extra::css`).
pub const CSS: &str = r#"
.xcard { background: @k_surface; border: 1px solid @k_border; border-radius: 8px; padding: 14px; }
.xcard.flat-end { border-top-right-radius: 8px; }
.xtile { background: @k_surface; border: 1px solid @k_border; border-radius: 6px; padding: 12px; }
.xdivider { background: @k_border; min-height: 1px; }
.xrow { border-radius: 6px; padding: 0; }
.xtitle { font-size: 22px; font-weight: 600; }
.xsub { font-size: 12px; color: @k_muted; }
.xcaps { font-size: 10px; font-weight: 600; color: @k_muted; letter-spacing: 0.4px; }
.xnote { font-size: 11px; color: @k_muted; }
.xvalue { font-size: 22px; font-weight: 600; font-feature-settings: "tnum"; }
.xvalue.warn { color: @k_gold; }
.xvalue.ok { color: @k_teal; }
.xvalue.error { color: @k_coral; }
.xvalue.accent { color: @k_accent_text; }
.xvalue.muted { color: @k_dim; }
.xmono { font-family: "JetBrains Mono", "DejaVu Sans Mono", monospace; font-size: 12px; }
.xempty { background: @k_sunken; border: 1px dashed @k_border; border-radius: 6px; padding: 16px; }
.xready { background: @k_bg; border: 1px solid @k_border; border-radius: 6px; padding: 10px 12px; }
.xlist-row { padding: 9px 8px; border-radius: 6px; }
.xlist-row.sel { background: @k_raised; }
.xtab { padding: 4px 8px; border-radius: 4px; font-size: 12px; color: @k_muted; }
.xtab.on { background: @k_surface2; color: @k_text; font-weight: 600; }
switch { padding: 0; margin: 0; }
switch:disabled { opacity: 0.55; }
"#;

/// A section title in capitals (the design's "COMO O MOTOR USA O COFRE").
pub fn caps(text: &str) -> gtk::Label {
    let l = label(&text.to_uppercase(), &["xcaps"]);
    line_height(&l, 12);
    l
}

/// The marker of something the service does not offer yet. The reason (what is missing) goes in the tooltip.
pub fn soon_chip(reason: &str) -> gtk::Box {
    marker(tr("not available yet"), reason)
}

/// The marker of something planned that is not there yet. The reason (what is missing) goes in the tooltip.
pub fn later_chip(reason: &str) -> gtk::Box {
    marker(tr("in a later version"), reason)
}

/// A muted chip with a tooltip: "in a later version", "not available yet", ... (people words, never the plan's
/// phase names).
pub fn marker(text: &str, reason: &str) -> gtk::Box {
    let c = chip(&Chip::new(text, Tone::Muted));
    c.set_tooltip_text(Some(reason));
    c.set_widget_name("soon");
    c
}

/// A number with its label and note (the design's "métrica": 85 px tall in the wide window).
pub fn tile(name: &str, title: &str, value: &str, note: &str, tone: Tone) -> gtk::Box {
    let t = vbox(3);
    t.add_css_class("xtile");
    t.set_widget_name(name);
    let l = label(title, &["xnote"]);
    line_height(&l, 13);
    let v = label(value, &["xvalue", tone.class()]);
    line_height(&v, 27);
    let n = label(note, &["xnote", "dim"]);
    line_height(&n, 13);
    t.append(&l);
    t.append(&v);
    t.append(&n);
    t
}

/// A row with a text and a switch. `real` rows follow the person; the others stay off the person's reach and say why.
pub fn switch_row(text: &str, on: bool, sensitive: bool) -> (gtk::Box, gtk::Switch) {
    let row = hbox(8);
    row.set_size_request(-1, 22);
    let l = widgets::ellipsized(text, &["t12"]);
    line_height(&l, 15);
    row.append(&l);
    let sw = gtk::Switch::new();
    sw.set_active(on);
    sw.set_sensitive(sensitive);
    sw.set_valign(gtk::Align::Center);
    row.append(&sw);
    (row, sw)
}

/// What stands in a switch's place when the service does not give the value: a dim "—" as wide as a switch, never on
/// or off. The reason goes in the tooltip.
pub fn unknown_mark(reason: &str) -> gtk::Label {
    let l = label("—", &["dim", "t12"]);
    l.set_widget_name("unknown");
    l.set_size_request(40, -1);
    l.set_xalign(0.5);
    l.set_valign(gtk::Align::Center);
    l.set_tooltip_text(Some(reason));
    l
}

/// A row of a setting the service does not have: the text and [`unknown_mark`], with the reason in the tooltip.
pub fn unknown_row(text: &str, reason: &str) -> gtk::Box {
    let row = hbox(8);
    row.set_size_request(-1, 22);
    let l = widgets::ellipsized(text, &["t12"]);
    line_height(&l, 15);
    row.append(&l);
    row.append(&unknown_mark(reason));
    row.set_tooltip_text(Some(reason));
    row
}

/// Keeps a block from widening its column: no expansion of its own (a child's `hexpand` stops here) and its wrapping
/// labels ask for no width (they wrap at whatever the column gives).
pub fn hold_width(w: &impl IsA<gtk::Widget>) {
    fn walk(w: &gtk::Widget) {
        if let Some(l) = w.downcast_ref::<gtk::Label>() {
            if l.wraps() {
                l.set_max_width_chars(1);
            }
        }
        let mut c = w.first_child();
        while let Some(ch) = c {
            walk(&ch);
            c = ch.next_sibling();
        }
    }
    w.set_hexpand(false);
    walk(w.upcast_ref());
}

/// The honest empty state of a block: dashed box, icon, a title and the sentence that says what is missing.
pub fn empty_block(name: &str, ic: &'static str, title: &str, text: &str) -> gtk::Box {
    let b = hbox(12);
    b.add_css_class("xempty");
    b.set_widget_name(name);
    let i = icon(ic, 16, &["muted-fg"]);
    i.set_valign(gtk::Align::Start);
    b.append(&i);
    let col = vbox(3);
    col.set_hexpand(true);
    col.append(&widgets::wrapping(title, &["t12", "semibold"]));
    col.append(&widgets::wrapping(text, &["xnote"]));
    b.append(&col);
    b
}

/// The page frame: a vertical scroller with the content clamped at `max` px and the page's padding. Returns the
/// frame and the box the content goes in.
pub fn page_frame(max: i32) -> (gtk::Box, gtk::Box, Clamp) {
    let root = vbox(0);
    root.set_hexpand(true);
    root.set_vexpand(true);
    let body = vbox(0);
    body.set_margin_top(0);
    body.set_margin_bottom(10);
    let clamp = Clamp::new(max, &body);
    clamp.set_hexpand(true);
    let scroller = gtk::ScrolledWindow::new();
    scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    scroller.set_vexpand(true);
    scroller.set_hexpand(true);
    scroller.set_child(Some(&clamp));
    root.append(&scroller);
    (root, body, clamp)
}

/// Title (22 px) and subtitle of a page, with an optional chip at the far end.
pub fn page_header(title: &str, subtitle: &str) -> (gtk::Box, gtk::Label, gtk::Label) {
    let head = hbox(12);
    let col = vbox(2);
    col.set_hexpand(true);
    // wraps instead of widening the window (the narrow layout is 480 px)
    let t = widgets::wrapping(title, &["xtitle"]);
    t.set_max_width_chars(40);
    line_height(&t, 27);
    let s = widgets::wrapping(subtitle, &["xsub", "t12"]);
    s.set_max_width_chars(80);
    line_height(&s, 15);
    col.append(&t);
    col.append(&s);
    head.append(&col);
    (head, t, s)
}

/// A card with the capitals title (and an optional marker at the far end). Returns the card and the box the rows go in
/// (the design's panels: 14 px of padding, 10 px between the title and the first row).
pub fn section_card(name: &str, title: &str, marker: Option<gtk::Box>) -> (gtk::Box, gtk::Box) {
    section_card_with(name, title, marker.map(|m| m.upcast()))
}

/// [`section_card`] with any widget at the far end (a count, a button).
pub fn section_card_with(
    name: &str,
    title: &str,
    marker: Option<gtk::Widget>,
) -> (gtk::Box, gtk::Box) {
    let card = vbox(0);
    card.add_css_class("xcard");
    card.set_widget_name(name);
    let head = hbox(8);
    head.append(&caps(title));
    head.append(&widgets::spacer());
    if let Some(m) = marker {
        head.append(&m);
    }
    card.append(&head);
    let body = vbox(10);
    body.set_margin_top(10);
    card.append(&body);
    (card, body)
}

/// A labelled field that shows a value the person cannot change here (yet): label, a dark field, a hint (none when
/// `hint` is empty).
pub fn locked_field(name: &str, title: &str, value: &str, hint: &str) -> gtk::Box {
    let b = vbox(6);
    b.set_widget_name(name);
    let t = label(title, &["xsub"]);
    line_height(&t, 15);
    b.append(&t);
    let f = hbox(0);
    f.add_css_class("field");
    f.set_size_request(-1, 38);
    let v = label(value, &["xmono", "dim"]);
    v.set_valign(gtk::Align::Center);
    f.append(&v);
    b.append(&f);
    if !hint.is_empty() {
        let h = widgets::wrapping(hint, &["xnote"]);
        h.set_max_width_chars(60);
        b.append(&h);
    }
    b
}

mod fit_imp {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    use gtk::glib;
    use gtk::prelude::*;
    use gtk::subclass::prelude::*;

    /// What the page does with a new width.
    pub type OnWidth = Rc<dyn Fn(i32)>;

    #[derive(Default)]
    pub struct Fit {
        pub child: RefCell<Option<gtk::Widget>>,
        pub floor: Cell<i32>,
        pub width: Cell<i32>,
        pub on_width: RefCell<Option<OnWidth>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Fit {
        const NAME: &'static str = "MindFit";
        type Type = super::Fit;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for Fit {
        fn dispose(&self) {
            if let Some(c) = self.child.take() {
                c.unparent();
            }
        }
    }

    impl WidgetImpl for Fit {
        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            let Some(child) = self.child.borrow().clone() else {
                return (0, 0, -1, -1);
            };
            if orientation == gtk::Orientation::Horizontal {
                // never more than the floor: the page rearranges for the width it gets instead of forcing the window
                let (min, nat, _, _) = child.measure(orientation, for_size);
                (min.min(self.floor.get()), nat, -1, -1)
            } else {
                let (cmin, _, _, _) = child.measure(gtk::Orientation::Horizontal, -1);
                let w = if for_size < 0 { -1 } else { for_size.max(cmin) };
                let (min, nat, _, _) = child.measure(orientation, w);
                (min, nat, -1, -1)
            }
        }

        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            let Some(child) = self.child.borrow().clone() else {
                return;
            };
            if self.width.replace(width) != width {
                if let Some(f) = self.on_width.borrow().clone() {
                    // the arrangement changes after this allocation, never inside it
                    glib::idle_add_local_once(move || f(width));
                }
            }
            let (cmin, _, _, _) = child.measure(gtk::Orientation::Horizontal, -1);
            child.allocate(width.max(cmin), height, baseline, None);
        }
    }
}

gtk::glib::wrapper! {
    /// A page's content that follows the width it is given: it asks the window for no more than `floor` px, tells
    /// the page each new width (after the allocation) so the page can rearrange its columns, and clips the one frame
    /// in between. The page's own arrangement must fit the width it chose it for.
    pub struct Fit(ObjectSubclass<fit_imp::Fit>) @extends gtk::Widget;
}

impl Fit {
    pub fn new(child: &impl IsA<gtk::Widget>, floor: i32) -> Self {
        use gtk::subclass::prelude::ObjectSubclassIsExt;
        let f: Fit = gtk::glib::Object::new();
        f.imp().floor.set(floor);
        f.set_overflow(gtk::Overflow::Hidden);
        f.set_hexpand(true);
        child.set_parent(&f);
        *f.imp().child.borrow_mut() = Some(child.clone().upcast());
        f
    }

    /// Calls `f` with every new width, once the allocation is done.
    pub fn connect_width(&self, f: impl Fn(i32) + 'static) {
        use gtk::subclass::prelude::ObjectSubclassIsExt;
        *self.imp().on_width.borrow_mut() = Some(std::rc::Rc::new(f));
    }

    /// The last width it was given (0 before the first allocation).
    pub fn given(&self) -> i32 {
        use gtk::subclass::prelude::ObjectSubclassIsExt;
        self.imp().width.get()
    }
}

/// The widest minimum among the visible children of `b`, leaving out `skip` (the panels a layout moved into it).
pub fn children_min(b: &gtk::Box, skip: &[&gtk::Widget]) -> i32 {
    let mut m = 0;
    let mut c = b.first_child();
    while let Some(w) = c {
        if w.is_visible() && !skip.contains(&&w) {
            m = m.max(w.measure(gtk::Orientation::Horizontal, -1).0);
        }
        c = w.next_sibling();
    }
    m
}

/// Buttons that wrap onto more lines when the width is short (never a row wider than the window).
pub fn button_row(buttons: &[&gtk::Button]) -> gtk::FlowBox {
    let f = gtk::FlowBox::new();
    f.set_selection_mode(gtk::SelectionMode::None);
    f.set_homogeneous(false);
    f.set_max_children_per_line(10);
    f.set_column_spacing(8);
    f.set_row_spacing(8);
    f.set_valign(gtk::Align::Start);
    for b in buttons {
        widgets::flow_add(&f, *b, 0);
    }
    f
}
