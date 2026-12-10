//! Pieces the inspector and the detail page share: chips row, epistemic chain, confidence meter, evidence cards,
//! assertion rows. Everything from a note is set with `set_text` on plain labels, never as markup.

use std::rc::Rc;

use gtk::prelude::*;

use super::widgets::{self, chip, hbox, icon, label, vbox};
use crate::explore::{self, AssertionView, EvidenceView, Status};
use crate::i18n::tr;
use crate::vm::{Chip, Tone};

/// Chips that wrap onto more lines when the space is short.
/// A few chips on one line (a header's chips: they never wrap under the title).
pub fn chips_line(chips: &[Chip]) -> gtk::Box {
    let b = hbox(6);
    b.set_valign(gtk::Align::Center);
    for c in chips {
        b.append(&chip(c));
    }
    b
}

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

/// The confidence meter: bar and number, the service's own number (a confirmed fact has none: full bar, "—").
pub fn meter(status: &explore::Status, confidence: f64) -> gtk::Box {
    let (fraction, text) = explore::shown_confidence(status, confidence);
    let tone = status.tone();
    let row = hbox(10);
    row.set_widget_name("confidence-meter");
    // confirmed by a person: there is no number, so no bar that looks like one (full or empty)
    if *status == explore::Status::Confirmed {
        let l = widgets::wrapping(
            tr("No number: your confirmation is the premise, not a sum of sources."),
            &["t12", "muted"],
        );
        l.set_widget_name("confidence-none");
        row.append(&l);
        return row;
    }
    let bar = gtk::ProgressBar::new();
    bar.add_css_class("meter");
    bar.add_css_class(tone.class());
    bar.set_fraction(fraction);
    bar.set_hexpand(true);
    bar.set_valign(gtk::Align::Center);
    row.append(&bar);
    row.append(&label(&text, &["tnum", "semibold"]));
    row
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
