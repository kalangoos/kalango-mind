//! Pieces the inspector and the detail page share: chips row, epistemic chain, confidence meter, evidence cards,
//! assertion rows. Everything from a note is set with `set_text` on plain labels, never as markup.

use std::rc::Rc;

use gtk::prelude::*;

use super::widgets::{self, chip, hbox, icon, label, vbox};
use crate::explore::{self, AssertionView, Status};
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
        let c = chip(&Chip::new(s.label(), if on { s.tone() } else { Tone::Muted }));
        if !on {
            c.add_css_class("chain-off");
        }
        row.append(&c);
    }
    row
}

/// The confidence meter: bar and number. The number is the service's own; the calculation is not shown because
/// the service does not carry it (docs/TELAS-PEDIDOS-SERVICO.md).
pub fn meter(confidence: f64, tone: Tone) -> gtk::Box {
    let (fraction, text) = explore::meter(confidence);
    let row = hbox(10);
    row.set_widget_name("confidence-meter");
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

/// One evidence the service lists as `path#^block`: the note's name and where in it.
pub fn evidence_card(i: usize, source: &str) -> gtk::Box {
    let card = vbox(4);
    card.add_css_class("card");
    card.set_widget_name(&format!("evidence-{i}"));
    let path = source.split("#^").next().unwrap_or(source);
    let name = path.rsplit('/').next().unwrap_or(path);
    let name = name.strip_suffix(".md").unwrap_or(name);
    let head = hbox(6);
    head.append(&icon("doc", 13, &["text2"]));
    head.append(&widgets::ellipsized(name, &["card-title"]));
    card.append(&head);
    let place = widgets::wrapping(source, &["mono", "t11", "muted"]);
    place.set_selectable(true);
    card.append(&place);
    card
}

/// The sentence the service does not answer yet, said once under the evidences.
pub fn evidence_gap() -> gtk::Label {
    widgets::wrapping(
        tr("The service lists where each evidence is, not yet its excerpt, its SHA-256 or its own provenance."),
        &["t11", "muted"],
    )
}

/// A row of the assertions list: the text, the state, the confidence and the outside-content mark.
pub fn assertion_row(i: usize, a: &AssertionView, on_open: Rc<dyn Fn(String)>) -> gtk::Button {
    let b = gtk::Button::new();
    b.add_css_class("litem");
    b.set_widget_name(&format!("assertion-{i}"));
    let row = hbox(8);
    let col = vbox(4);
    col.set_hexpand(true);
    col.append(&widgets::wrapping(&a.text, &["t12", "medium"]));
    let (_, conf) = explore::meter(a.confidence);
    let mut chips = vec![Chip::new(a.status.label(), a.status.tone())];
    for k in &a.taint {
        chips.push(Chip::new(crate::i18n::trf("taint: {kind}", &[("kind", k.clone())]), Tone::Error));
    }
    let meta = hbox(6);
    meta.append(&chips_row(&chips));
    meta.append(&label(&conf, &["tnum", "t11", "muted"]));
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
