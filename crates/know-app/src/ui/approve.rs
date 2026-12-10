//! The decision controls the queue, the detail and "Why" share.
//!
//! - [`Approve`]: "Aprovar na memória" runs the protected click of `confirm.rs` on the worker (the item's facts are
//!   asked of the service and checked by the rule before the token is read; the token is read at the click, sent
//!   through the socket and wiped); when the key is gone it offers "Pedir nova chave" (`reissue`), and the person
//!   clicks again.
//! - [`Act`]: a one-target action of the service (reject a review, erase a held excerpt) that asks for a second
//!   click before it runs, and says what happened.
//! - [`decision_bar`] and [`watch_width`]: the bar under a decision, and the width the decision pages fit to.
//! - [`wrap_row`]: buttons and chips at their own width, wrapped onto more lines when they do not fit.

use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;

use gtk::glib;
use gtk::prelude::*;

use super::extra;
use super::widgets::{self, button, hbox, vbox, Kind};
use super::Ctx;
use crate::api::ApiError;
use crate::confirm::{self, Refusal};
use crate::i18n::{tr, trf};
use crate::queue;
use crate::vm::Tone;

/// What the worker answers to an [`Approve`].
enum Outcome {
    Confirmed(Result<String, Refusal>),
    Renewed(Result<(), ApiError>),
}

fn set_tone(l: &gtk::Label, tone: Option<Tone>) {
    for c in ["ok-fg", "warn-fg", "error-fg", "muted"] {
        l.remove_css_class(c);
    }
    l.add_css_class(match tone {
        Some(Tone::Ok) => "ok-fg",
        Some(Tone::Warn) => "warn-fg",
        Some(Tone::Error) => "error-fg",
        _ => "muted",
    });
}

/// Called with the review decided and the confirmed assertion's id.
type Confirmed = Rc<dyn Fn(&str, String)>;
/// Called with the target and the outcome of an armed action.
type Finished = Rc<dyn Fn(&str, Result<(), ApiError>)>;

pub struct Approve {
    pub button: gtk::Button,
    /// The answer line and "Pedir nova chave" (place it near the button).
    pub status: gtk::Box,
    message: gtk::Label,
    renew: gtk::Button,
    ctx: Rc<Ctx>,
    key: &'static str,
    review: RefCell<Option<String>>,
    allowed: RefCell<Result<(), String>>,
    busy: Cell<bool>,
    generation: Cell<u64>,
    /// The review the request in flight is about (the selection may move on meanwhile).
    inflight: RefCell<Option<String>>,
    done: RefCell<Option<Confirmed>>,
}

impl Approve {
    /// `key` names this control's answers (unique per screen).
    pub fn new(ctx: Rc<Ctx>, key: &'static str, text: &str) -> Rc<Approve> {
        let b = button(text, Kind::Primary);
        b.set_widget_name("btn-approve");
        let status = vbox(6);
        status.set_widget_name("approve-status");
        let message = widgets::wrapping("", &["t11", "muted"]);
        message.set_widget_name("approve-message");
        let renew = button(tr("Ask for a new key"), Kind::Secondary);
        renew.set_widget_name("btn-reissue");
        renew.set_halign(gtk::Align::Start);
        status.append(&message);
        status.append(&renew);
        status.set_visible(false);
        renew.set_visible(false);
        let me = Rc::new(Approve {
            button: b,
            status,
            message,
            renew,
            ctx,
            key,
            review: RefCell::new(None),
            allowed: RefCell::new(Err(String::new())),
            busy: Cell::new(false),
            generation: Cell::new(0),
            inflight: RefCell::new(None),
            done: RefCell::new(None),
        });
        let w = Rc::downgrade(&me);
        me.button.connect_clicked(move |_| {
            if let Some(me) = w.upgrade() {
                me.click();
            }
        });
        let w = Rc::downgrade(&me);
        me.renew.connect_clicked(move |_| {
            if let Some(me) = w.upgrade() {
                me.ask_new_key();
            }
        });
        let w = Rc::downgrade(&me);
        me.ctx.on_answer(
            key,
            Rc::new(move |g, payload| {
                if let Some(me) = w.upgrade() {
                    if g == me.generation.get() {
                        if let Some(Ok(o)) = extra::take::<Outcome>(payload) {
                            me.answered(o);
                        }
                    }
                }
            }),
        );
        me
    }

    /// Called with the confirmed assertion's id after a confirmation.
    pub fn on_confirmed(&self, f: impl Fn(&str, String) + 'static) {
        *self.done.borrow_mut() = Some(Rc::new(f));
    }

    /// The review the button decides and whether the service allows it (`Err` = the reason; the screen writes it
    /// near the button). `None` while the next item loads: the button is off, never bound to the previous item. A
    /// request in flight keeps the button off until its answer, which still arrives (toast and refresh) even if
    /// the selection moved on.
    pub fn set_review(&self, review: Option<&str>, allowed: Result<(), String>) {
        let same = self.review.borrow().as_deref() == review;
        *self.review.borrow_mut() = review.map(str::to_owned);
        *self.allowed.borrow_mut() = allowed;
        if !same {
            if self.busy.get() {
                self.message.set_text("");
                self.status.set_visible(false);
                self.renew.set_visible(false);
            } else {
                self.say(None, None);
            }
        }
        self.sync();
    }

    /// Whether the answer in flight is about the review on screen.
    fn on_screen(&self) -> bool {
        *self.inflight.borrow() == *self.review.borrow()
    }

    fn sync(&self) {
        self.button.set_sensitive(queue::button_on(
            self.review.borrow().as_deref(),
            &self.allowed.borrow(),
            self.busy.get(),
        ));
        self.button.set_tooltip_text(match &*self.allowed.borrow() {
            Err(r) if !r.is_empty() => Some(r.as_str()),
            _ => None,
        });
    }

    fn say(&self, text: Option<&str>, tone: Option<Tone>) {
        self.message.set_text(text.unwrap_or(""));
        set_tone(&self.message, tone);
        self.status.set_visible(text.is_some());
        if text.is_none() {
            self.renew.set_visible(false);
        }
    }

    fn click(self: &Rc<Self>) {
        let Some(review) = self.review.borrow().clone() else {
            return;
        };
        if self.allowed.borrow().is_err() || self.busy.get() {
            return;
        }
        self.busy.set(true);
        self.renew.set_visible(false);
        self.say(Some(tr("Confirming…")), None);
        self.sync();
        let g = self.generation.get() + 1;
        self.generation.set(g);
        *self.inflight.borrow_mut() = Some(review.clone());
        extra::submit(&self.ctx, self.key, g, move |sock: &Path| {
            Ok::<Outcome, ApiError>(Outcome::Confirmed(confirm::approve(sock, &review)))
        });
    }

    fn ask_new_key(self: &Rc<Self>) {
        let Some(review) = self.review.borrow().clone() else {
            return;
        };
        if self.busy.get() {
            return;
        }
        self.busy.set(true);
        self.renew.set_sensitive(false);
        self.say(Some(tr("Asking the service for a new key…")), None);
        self.sync();
        let g = self.generation.get() + 1;
        self.generation.set(g);
        *self.inflight.borrow_mut() = Some(review.clone());
        extra::submit(&self.ctx, self.key, g, move |sock: &Path| {
            Ok::<Outcome, ApiError>(Outcome::Renewed(queue::reissue(sock, &review)))
        });
    }

    fn answered(&self, o: Outcome) {
        self.busy.set(false);
        self.renew.set_sensitive(true);
        if !self.on_screen() {
            // the person moved to another item meanwhile: the outcome is told by a toast, the screen keeps the
            // item it shows now
            match &o {
                Outcome::Confirmed(Ok(_)) => {}
                Outcome::Confirmed(Err(r)) => self.ctx.toast(&r.text(), Tone::Error),
                Outcome::Renewed(Ok(())) => self.ctx.toast(tr("A new key is ready."), Tone::Ok),
                Outcome::Renewed(Err(e)) => {
                    self.ctx.toast(&crate::explore::error_text(e), Tone::Error)
                }
            }
            if let Outcome::Confirmed(Ok(id)) = o {
                self.ctx.toast(tr("Confirmed by you."), Tone::Ok);
                let f = self.done.borrow().clone();
                let review = self.inflight.borrow().clone().unwrap_or_default();
                if let Some(f) = f {
                    f(&review, id);
                }
            }
            self.sync();
            return;
        }
        match o {
            Outcome::Confirmed(Ok(id)) => {
                self.say(Some(tr("Confirmed by you.")), Some(Tone::Ok));
                *self.allowed.borrow_mut() = Err(tr("Already decided.").to_owned());
                self.sync();
                self.ctx.toast(tr("Confirmed by you."), Tone::Ok);
                let f = self.done.borrow().clone();
                let review = self.inflight.borrow().clone().unwrap_or_default();
                if let Some(f) = f {
                    f(&review, id);
                }
                return;
            }
            Outcome::Confirmed(Err(r)) => {
                let tone = if r == Refusal::NoToken {
                    Tone::Warn
                } else {
                    Tone::Error
                };
                self.say(Some(&r.text()), Some(tone));
                // a missing key, or one that is not in a safe place (a link, another owner, open to others): the
                // service burns that file and writes a fresh one, so both can be asked again from here
                self.renew.set_visible(renewable(&r));
                // the item's facts, asked at the click, say no (they changed since the screen loaded): the button
                // stays off with that reason until the screen binds the item again
                if let Refusal::Gate(why) = r {
                    *self.allowed.borrow_mut() = Err(why);
                }
            }
            Outcome::Renewed(Ok(())) => {
                self.renew.set_visible(false);
                // the button's own words: "Aprovar na memória" in the queue, "Confirmar" in the detail
                let button = self
                    .button
                    .label()
                    .map(|l| l.to_string())
                    .unwrap_or_default();
                self.say(
                    Some(&trf(
                        "A new key is ready. Click “{button}” again to confirm.",
                        &[("button", button)],
                    )),
                    Some(Tone::Ok),
                );
            }
            Outcome::Renewed(Err(e)) => {
                self.say(Some(&crate::explore::error_text(&e)), Some(Tone::Error));
                self.renew.set_visible(true);
            }
        }
        self.sync();
    }
}

/// Whether “Ask for a new key” helps after this refusal: the service's `reissue` removes the old key file
/// (without following a link) and writes a fresh private one.
fn renewable(r: &Refusal) -> bool {
    matches!(r, Refusal::NoToken | Refusal::Unsafe)
}

/// A service action on one target that asks for a second click (it cannot be undone).
pub struct Act {
    pub button: gtk::Button,
    text: String,
    again: String,
    ctx: Rc<Ctx>,
    key: &'static str,
    target: RefCell<Option<String>>,
    allowed: RefCell<Result<(), String>>,
    armed: Cell<u64>,
    busy: Cell<bool>,
    generation: Cell<u64>,
    /// The target of the request in flight (the selection may move on meanwhile).
    inflight: RefCell<Option<String>>,
    job: fn(&Path, &str) -> Result<(), ApiError>,
    done: RefCell<Option<Finished>>,
}

impl Act {
    /// `again` is the label of the armed button ("Rejeitar de vez?").
    pub fn new(
        ctx: Rc<Ctx>,
        key: &'static str,
        text: &str,
        again: &str,
        kind: Kind,
        job: fn(&Path, &str) -> Result<(), ApiError>,
    ) -> Rc<Act> {
        let b = button(text, kind);
        let me = Rc::new(Act {
            button: b,
            text: text.to_owned(),
            again: again.to_owned(),
            ctx,
            key,
            target: RefCell::new(None),
            allowed: RefCell::new(Err(String::new())),
            armed: Cell::new(0),
            busy: Cell::new(false),
            generation: Cell::new(0),
            inflight: RefCell::new(None),
            job,
            done: RefCell::new(None),
        });
        let w = Rc::downgrade(&me);
        me.button.connect_clicked(move |_| {
            if let Some(me) = w.upgrade() {
                me.click();
            }
        });
        let w = Rc::downgrade(&me);
        me.ctx.on_answer(
            key,
            Rc::new(move |g, payload| {
                if let Some(me) = w.upgrade() {
                    if g == me.generation.get() {
                        if let Some(r) = extra::take::<()>(payload) {
                            me.busy.set(false);
                            me.sync();
                            let f = me.done.borrow().clone();
                            let target = me.inflight.borrow_mut().take().unwrap_or_default();
                            if let Some(f) = f {
                                f(&target, r);
                            }
                        }
                    }
                }
            }),
        );
        me
    }

    /// Called with the target the action ran on (maybe no longer the one on screen) and the outcome.
    pub fn on_done(&self, f: impl Fn(&str, Result<(), ApiError>) + 'static) {
        *self.done.borrow_mut() = Some(Rc::new(f));
    }

    /// `None` while the next item loads: off, never bound to the previous item. A request in flight keeps the
    /// button off until its answer arrives.
    pub fn set_target(&self, target: Option<&str>, allowed: Result<(), String>) {
        *self.target.borrow_mut() = target.map(str::to_owned);
        *self.allowed.borrow_mut() = allowed;
        self.disarm();
    }

    fn disarm(&self) {
        self.armed.set(self.armed.get() + 1);
        self.button.set_label(&self.text);
        self.sync();
    }

    fn sync(&self) {
        self.button.set_sensitive(queue::button_on(
            self.target.borrow().as_deref(),
            &self.allowed.borrow(),
            self.busy.get(),
        ));
        self.button.set_tooltip_text(match &*self.allowed.borrow() {
            Err(r) if !r.is_empty() => Some(r.as_str()),
            _ => None,
        });
    }

    fn click(self: &Rc<Self>) {
        let Some(target) = self.target.borrow().clone() else {
            return;
        };
        if self.allowed.borrow().is_err() || self.busy.get() {
            return;
        }
        // first click arms (4 s), the second runs
        if self.button.label().as_deref() != Some(self.again.as_str()) {
            let serial = self.armed.get() + 1;
            self.armed.set(serial);
            self.button.set_label(&self.again);
            let w = Rc::downgrade(self);
            glib::timeout_add_seconds_local_once(4, move || {
                if let Some(me) = w.upgrade() {
                    if me.armed.get() == serial && !me.busy.get() {
                        me.disarm();
                    }
                }
            });
            return;
        }
        self.busy.set(true);
        self.button.set_label(&self.text);
        self.sync();
        let g = self.generation.get() + 1;
        self.generation.set(g);
        *self.inflight.borrow_mut() = Some(target.clone());
        let job = self.job;
        extra::submit(&self.ctx, self.key, g, move |sock: &Path| {
            job(sock, &target)
        });
    }
}

/// A button that asks for a second click within 4 s before `fire` runs: for cards that each carry their own
/// irreversible action (the screen's [`Act`] serves one target at a time).
pub fn two_click(text: &str, again: &str, kind: Kind, fire: impl Fn() + 'static) -> gtk::Button {
    let b = button(text, kind);
    let serial = Rc::new(Cell::new(0u64));
    let (text, again) = (text.to_owned(), again.to_owned());
    b.connect_clicked(move |b| {
        if b.label().as_deref() == Some(again.as_str()) {
            serial.set(serial.get() + 1);
            b.set_label(&text);
            b.set_sensitive(false);
            fire();
            return;
        }
        let s = serial.get() + 1;
        serial.set(s);
        b.set_label(&again);
        let (w, serial, text) = (b.downgrade(), serial.clone(), text.clone());
        glib::timeout_add_seconds_local_once(4, move || {
            if let Some(b) = w.upgrade() {
                if serial.get() == s {
                    b.set_label(&text);
                }
            }
        });
    });
    b
}

/// The bottom decision bar of the queue and the quarantine: buttons on the left, a note on the right.
/// The bar under a decision: its buttons and a note on what the decision does (returned to be updated).
pub fn decision_bar(buttons: &[&gtk::Button], note: &str) -> (gtk::Box, gtk::Label) {
    let bar = vbox(8);
    bar.add_css_class("sh-bar");
    // the design's bar: 10 px inside its border (`.sh-bar.decision` in the queue's rules)
    bar.add_css_class("decision");
    bar.set_widget_name("decision-bar");
    let row = hbox(12);
    // each button at its own width, as the design, and on a second line when they do not fit
    let b = wrap_row(8, 8);
    for x in buttons {
        b.append(*x);
    }
    b.set_hexpand(true);
    b.set_valign(gtk::Align::Center);
    row.append(&b);
    let n = widgets::wrapping(note, &["xnote"]);
    n.set_hexpand(false);
    // wide enough not to fall into one word per line: the buttons wrap first. Beside the buttons it asks for that
    // width and no more, so the buttons get the same room when the bar is measured as when it is laid out (a label
    // asked its width for a height answers narrower, and the buttons would wrap in one and not in the other)
    n.set_width_chars(26);
    n.set_max_width_chars(26);
    n.set_xalign(1.0);
    n.set_valign(gtk::Align::Center);
    row.append(&n);
    bar.append(&row);
    (bar, n)
}

/// A box whose children keep their natural width, from the left, and wrap onto more lines when they do not fit (a
/// FlowBox lines them up in columns, stretches them and spreads them over its row). Its minimum is its widest child.
pub fn wrap_row(gap_x: i32, gap_y: i32) -> gtk::Box {
    let b = hbox(0);
    b.set_layout_manager(Some(wrap::WrapLayout::new(gap_x, gap_y)));
    b
}

/// The lines `kids` take in `width`: each child at its natural width (never under its minimum), a new line when the
/// next one does not fit.
fn wrap_lines(kids: &[gtk::Widget], width: i32, gap: i32) -> Vec<Vec<(gtk::Widget, i32)>> {
    let mut lines = Vec::new();
    let mut line: Vec<(gtk::Widget, i32)> = Vec::new();
    let mut used = 0;
    for k in kids {
        let (min, nat, _, _) = k.measure(gtk::Orientation::Horizontal, -1);
        let w = nat.min(width).max(min);
        let need = if line.is_empty() { w } else { used + gap + w };
        if !line.is_empty() && need > width {
            lines.push(std::mem::take(&mut line));
            used = w;
        } else {
            used = need;
        }
        line.push((k.clone(), w));
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}

fn wrap_line_height(line: &[(gtk::Widget, i32)]) -> i32 {
    line.iter()
        .map(|(k, w)| k.measure(gtk::Orientation::Vertical, *w).1)
        .max()
        .unwrap_or(0)
}

mod wrap {
    use gtk::glib;
    use gtk::subclass::prelude::*;

    mod imp {
        use super::*;
        use gtk::prelude::*;
        use std::cell::Cell;

        #[derive(Default)]
        pub struct WrapLayout {
            pub gap_x: Cell<i32>,
            pub gap_y: Cell<i32>,
        }

        #[glib::object_subclass]
        impl ObjectSubclass for WrapLayout {
            const NAME: &'static str = "MindDecisionWrapLayout";
            type Type = super::WrapLayout;
            type ParentType = gtk::LayoutManager;
        }

        impl ObjectImpl for WrapLayout {}

        impl LayoutManagerImpl for WrapLayout {
            fn request_mode(&self, _widget: &gtk::Widget) -> gtk::SizeRequestMode {
                gtk::SizeRequestMode::HeightForWidth
            }

            fn measure(
                &self,
                widget: &gtk::Widget,
                orientation: gtk::Orientation,
                for_size: i32,
            ) -> (i32, i32, i32, i32) {
                let kids = crate::ui::parts::laid_out(widget);
                let (gx, gy) = (self.gap_x.get(), self.gap_y.get());
                if orientation == gtk::Orientation::Horizontal {
                    let min = kids
                        .iter()
                        .map(|k| k.measure(orientation, -1).0)
                        .max()
                        .unwrap_or(0);
                    let nat = kids
                        .iter()
                        .map(|k| k.measure(orientation, -1).1)
                        .sum::<i32>()
                        + gx * (kids.len() as i32 - 1).max(0);
                    (min, nat.max(min), -1, -1)
                } else {
                    let width = if for_size < 0 { i32::MAX } else { for_size };
                    let lines = super::super::wrap_lines(&kids, width, gx);
                    let h = lines
                        .iter()
                        .map(|l| super::super::wrap_line_height(l))
                        .sum::<i32>()
                        + gy * (lines.len() as i32 - 1).max(0);
                    (h, h, -1, -1)
                }
            }

            fn allocate(&self, widget: &gtk::Widget, width: i32, _height: i32, _baseline: i32) {
                let (gx, gy) = (self.gap_x.get(), self.gap_y.get());
                let kids = crate::ui::parts::laid_out(widget);
                let mut y = 0;
                for line in super::super::wrap_lines(&kids, width, gx) {
                    let lh = super::super::wrap_line_height(&line);
                    let mut x = 0;
                    for (k, cw) in line {
                        let ch = k.measure(gtk::Orientation::Vertical, cw).1.min(lh);
                        k.size_allocate(&gtk::Allocation::new(x, y + (lh - ch) / 2, cw, ch), -1);
                        x += cw + gx;
                    }
                    y += lh + gy;
                }
            }
        }
    }

    glib::wrapper! {
        pub struct WrapLayout(ObjectSubclass<imp::WrapLayout>) @extends gtk::LayoutManager;
    }

    impl WrapLayout {
        pub fn new(gap_x: i32, gap_y: i32) -> Self {
            let l: WrapLayout = glib::Object::new();
            l.imp().gap_x.set(gap_x);
            l.imp().gap_y.set(gap_y);
            l
        }
    }
}

/// Puts the note of a [`decision_bar`] under its buttons (`below`), for a bar too narrow to hold both side by side
/// (the 26 characters the note keeps beside the buttons would set the column's minimum), or back on their right.
pub fn decision_note_below(note: &gtk::Label, below: bool) {
    let Some(row) = note.parent().and_downcast::<gtk::Box>() else {
        return;
    };
    row.set_orientation(if below {
        gtk::Orientation::Vertical
    } else {
        gtk::Orientation::Horizontal
    });
    row.set_spacing(if below { 8 } else { 12 });
    note.set_width_chars(if below { -1 } else { 26 });
    note.set_max_width_chars(if below { 44 } else { 26 });
    note.set_xalign(if below { 0.0 } else { 1.0 });
}

/// Lets the title of a `kit::section_card` give way (ellipsized) instead of setting its card's minimum width: a
/// narrow detail column keeps the card's marker and loses the end of its title.
pub fn loose_title(card: &gtk::Box) {
    if let Some(l) = card
        .first_child()
        .and_then(|head| head.first_child())
        .and_downcast::<gtk::Label>()
    {
        loose_caps(&l);
    }
}

/// An ellipsized caps title that still shows whole when there is room: its natural width leaves out the letter
/// spacing, so it also takes a share of the row's spare width.
pub fn loose_caps(l: &gtk::Label) {
    l.set_ellipsize(gtk::pango::EllipsizeMode::End);
    l.set_hexpand(true);
}

/// Wraps `content` so that `fit` hears the width it is given, never what it asks for: the watcher is an overlay
/// left out of the measure. `fit` runs when the width changes, on idle (outside the size allocation, so it may
/// change sizes and move widgets). A page that fits itself to the width starts in its most compact arrangement, so
/// its first measure never forces the window wider than it was given.
pub fn watch_width(content: &impl IsA<gtk::Widget>, fit: impl Fn(i32) + 'static) -> gtk::Overlay {
    let over = gtk::Overlay::new();
    over.set_child(Some(content));
    let watcher = gtk::DrawingArea::new();
    watcher.set_can_target(false);
    watcher.set_can_focus(false);
    over.add_overlay(&watcher);
    over.set_measure_overlay(&watcher, false);
    let last = Rc::new(Cell::new(-1));
    let fit = Rc::new(fit);
    watcher.connect_resize(move |_, width, _| {
        if last.replace(width) == width {
            return;
        }
        let (last, fit) = (last.clone(), fit.clone());
        glib::idle_add_local_once(move || fit(last.get()));
    });
    over
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_or_unsafe_key_can_be_asked_again() {
        assert!(renewable(&Refusal::NoToken));
        assert!(renewable(&Refusal::Unsafe));
        assert!(!renewable(&Refusal::AgentSlice));
        assert!(!renewable(&Refusal::Gate(String::new())));
    }
}
