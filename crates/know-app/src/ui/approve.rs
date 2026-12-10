//! The decision controls the queue, the detail and "Why" share.
//!
//! - [`Approve`]: "Aprovar na memória" runs the protected click of `confirm.rs` on the worker (the token is read
//!   at the click, sent through the socket and wiped); when the key is gone it offers "Pedir nova chave"
//!   (`reissue`), and the person clicks again.
//! - [`Act`]: a one-target action of the service (reject a review, erase a held excerpt) that asks for a second
//!   click before it runs, and says what happened.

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
use crate::i18n::tr;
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

/// Called with the confirmed assertion's id.
type Confirmed = Rc<dyn Fn(String)>;
/// Called with the outcome of an armed action.
type Finished = Rc<dyn Fn(Result<(), ApiError>)>;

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
    pub fn on_confirmed(&self, f: impl Fn(String) + 'static) {
        *self.done.borrow_mut() = Some(Rc::new(f));
    }

    /// The review the button decides and whether the service allows it (`Err` = the reason, in the tooltip).
    pub fn set_review(&self, review: Option<&str>, allowed: Result<(), String>) {
        let same = self.review.borrow().as_deref() == review;
        *self.review.borrow_mut() = review.map(str::to_owned);
        *self.allowed.borrow_mut() = allowed;
        if !same {
            self.generation.set(self.generation.get() + 1);
            self.busy.set(false);
            self.say(None, None);
        }
        self.sync();
    }

    fn sync(&self) {
        let ok = self.review.borrow().is_some() && self.allowed.borrow().is_ok();
        self.button.set_sensitive(ok && !self.busy.get());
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
        extra::submit(&self.ctx, self.key, g, move |sock: &Path| {
            Ok::<Outcome, ApiError>(Outcome::Confirmed(confirm::approve(sock, &review)))
        });
    }

    fn ask_new_key(self: &Rc<Self>) {
        let Some(review) = self.review.borrow().clone() else {
            return;
        };
        self.busy.set(true);
        self.renew.set_sensitive(false);
        self.say(Some(tr("Asking the service for a new key…")), None);
        self.sync();
        let g = self.generation.get() + 1;
        self.generation.set(g);
        extra::submit(&self.ctx, self.key, g, move |sock: &Path| {
            Ok::<Outcome, ApiError>(Outcome::Renewed(queue::reissue(sock, &review)))
        });
    }

    fn answered(&self, o: Outcome) {
        self.busy.set(false);
        self.renew.set_sensitive(true);
        match o {
            Outcome::Confirmed(Ok(id)) => {
                self.say(Some(tr("Confirmed by you.")), Some(Tone::Ok));
                *self.allowed.borrow_mut() = Err(tr("Already decided.").to_owned());
                self.sync();
                self.ctx.toast(tr("Confirmed by you."), Tone::Ok);
                let f = self.done.borrow().clone();
                if let Some(f) = f {
                    f(id);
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
                self.renew.set_visible(r == Refusal::NoToken);
            }
            Outcome::Renewed(Ok(())) => {
                self.say(
                    Some(tr("A new key is ready. Click “Approve” again to confirm.")),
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
                            if let Some(f) = f {
                                f(r);
                            }
                        }
                    }
                }
            }),
        );
        me
    }

    pub fn on_done(&self, f: impl Fn(Result<(), ApiError>) + 'static) {
        *self.done.borrow_mut() = Some(Rc::new(f));
    }

    pub fn set_target(&self, target: Option<&str>, allowed: Result<(), String>) {
        if self.target.borrow().as_deref() != target {
            self.generation.set(self.generation.get() + 1);
            self.busy.set(false);
        }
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
        let ok = self.target.borrow().is_some() && self.allowed.borrow().is_ok();
        self.button.set_sensitive(ok && !self.busy.get());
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
        let job = self.job;
        extra::submit(&self.ctx, self.key, g, move |sock: &Path| {
            job(sock, &target)
        });
    }
}

/// The bottom decision bar of the queue and the quarantine: buttons on the left, a note on the right.
pub fn decision_bar(buttons: &[&gtk::Button], note: &str) -> gtk::Box {
    let bar = vbox(8);
    bar.add_css_class("sh-bar");
    bar.set_widget_name("decision-bar");
    let row = hbox(12);
    let b = super::kit::button_row(buttons);
    b.set_hexpand(true);
    row.append(&b);
    let n = widgets::wrapping(note, &["xnote"]);
    n.set_hexpand(false);
    // wide enough not to fall into one word per line: the buttons wrap first
    n.set_width_chars(26);
    n.set_max_width_chars(44);
    n.set_xalign(1.0);
    n.set_valign(gtk::Align::Center);
    row.append(&n);
    bar.append(&row);
    bar
}
