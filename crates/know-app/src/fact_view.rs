//! View model of one fact's "Linha do tempo" and "Por que você acredita nisso?" (docs/TELAS.md §3.1 items 3 and 5),
//! from what `show` returns: the validity, the chain of versions, the account of the confidence, the evidence and the
//! relations. Pure functions, tested without GTK. What `show` does not carry (who changed a version, the derivation
//! tree, "what would change the account") is not guessed: the screens say it and the requests are T2, W1, W2.

use crate::explore::{meter, Account, AssertionView, EvidenceView, Status, VersionView};
use crate::i18n::{tr, trf};
use crate::vm::Tone;

/// "since 18/11/2026 · no known end", "18/11/2026 → 03/12/2026", "—".
pub fn span(from: Option<&str>, to: Option<&str>) -> String {
    match (from, to) {
        (Some(f), Some(t)) => format!("{} → {}", crate::dates::day(f), crate::dates::day(t)),
        (Some(f), None) => trf(
            "since {date} · no known end",
            &[("date", crate::dates::day(f))],
        ),
        (None, Some(t)) => trf("until {date}", &[("date", crate::dates::day(t))]),
        (None, None) => tr("not informed").to_owned(),
    }
}

/// The words of a relation's kind.
pub fn relation_label(kind: &str) -> String {
    match kind {
        "sujeito" => tr("Subject").into(),
        "objeto" => tr("Object").into(),
        "substitui" => tr("Replaces").into(),
        "substituida_por" => tr("Replaced by").into(),
        "deriva_de" => tr("Derives from").into(),
        "origina" => tr("Gave rise to").into(),
        other => crate::explore::shown(other),
    }
}

/// `1 − (0,20 × 0,46)`: the independent sources' product as the design writes it (the same source counts once).
pub fn product_text(acc: &Account) -> String {
    let mut best: Vec<(&str, f64)> = Vec::new();
    for s in &acc.sources {
        match best.iter_mut().find(|(r, _)| *r == s.reference) {
            Some(b) => b.1 = b.1.max(s.weight),
            None => best.push((&s.reference, s.weight)),
        }
    }
    if best.is_empty() {
        return "—".to_owned();
    }
    let parts: Vec<String> = best.iter().map(|(_, w)| meter(1.0 - w).1).collect();
    format!("1 − ({})", parts.join(" × "))
}

/// The state of a version, in the chain: the current one, one it replaced, one that replaced it, retracted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VersionState {
    Current,
    Replaced,
    Retracted,
    Newer,
}

pub fn version_state(v: &VersionView) -> VersionState {
    match v.why.as_str() {
        "vigente" => VersionState::Current,
        "retratada" => VersionState::Retracted,
        "substitui" => VersionState::Newer,
        _ => VersionState::Replaced,
    }
}

pub fn version_label(v: &VersionView) -> (String, Tone) {
    match version_state(v) {
        VersionState::Current => (tr("current").into(), Tone::Ok),
        VersionState::Replaced => (tr("replaced").into(), Tone::Muted),
        VersionState::Retracted => (tr("retracted").into(), Tone::Error),
        VersionState::Newer => (tr("newer version").into(), Tone::Info),
    }
}

/// Whether a version still holds today (the filter "Só válidas hoje").
pub fn holds_today(v: &VersionView) -> bool {
    v.to.is_none()
        && matches!(
            version_state(v),
            VersionState::Current | VersionState::Newer
        )
}

/// One bar of a lane, in fractions of the axis (0..1).
#[derive(Clone, Debug, PartialEq)]
pub struct Bar {
    pub start: f64,
    pub end: f64,
    pub text: String,
    pub tone: Tone,
    /// Drawn dashed: a version that no longer holds.
    pub ended: bool,
}

/// The axis and the two lanes of the timeline.
#[derive(Clone, Debug, PartialEq)]
pub struct Lanes {
    /// Seconds since the epoch at the left and right ends.
    pub from: i64,
    pub to: i64,
    /// Where "today" falls (0..1).
    pub today: f64,
    pub world: Vec<Bar>,
    pub record: Vec<Bar>,
    /// `(fraction, text)` of the ticks (months or years, as fits).
    pub ticks: Vec<(f64, String)>,
}

impl Lanes {
    /// Where `t` falls on the axis (0..1).
    pub fn at(&self, t: i64) -> f64 {
        frac(t, self.from, self.to)
    }

    /// The time at a fraction of the axis (a click on it).
    pub fn time(&self, f: f64) -> i64 {
        self.from + ((self.to - self.from) as f64 * f.clamp(0.0, 1.0)).round() as i64
    }
}

fn frac(t: i64, from: i64, to: i64) -> f64 {
    if to <= from {
        return 0.0;
    }
    ((t - from) as f64 / (to - from) as f64).clamp(0.0, 1.0)
}

/// Lays the fact's validity (world lane) and its versions (record lane) on one axis that ends a little after
/// `now` (seconds). Dates that do not parse are left out, never guessed.
pub fn lanes(a: &AssertionView, now: i64) -> Lanes {
    let ep = |s: &str| crate::dates::epoch(s);
    let mut points: Vec<i64> = vec![now];
    for v in &a.versions {
        points.extend(ep(&v.from));
        points.extend(v.to.as_deref().and_then(ep));
    }
    let validity = a.validity.clone().unwrap_or_default();
    for t in [
        &validity.world_from,
        &validity.world_to,
        &validity.record_from,
        &validity.record_to,
    ] {
        points.extend(t.as_deref().and_then(ep));
    }
    let min = points.iter().copied().min().unwrap_or(now);
    let max = points.iter().copied().max().unwrap_or(now);
    // a margin on both sides: a week before the first point (no empty half when the fact is new) and three weeks
    // after the last one (room for "today" and the open end)
    let pad = (max - min) / 8;
    let (from, to) = (min - pad.max(7 * 86_400), max + pad.max(21 * 86_400));
    let mut world = Vec::new();
    if validity.world_from.is_some() || validity.world_to.is_some() {
        let s = validity.world_from.as_deref().and_then(ep).unwrap_or(from);
        let e = validity.world_to.as_deref().and_then(ep).unwrap_or(to);
        world.push(Bar {
            start: frac(s, from, to),
            end: frac(e, from, to),
            text: format!(
                "{} · {}",
                a.text,
                span(validity.world_from.as_deref(), validity.world_to.as_deref())
            ),
            tone: a.status.tone(),
            ended: validity.world_to.is_some(),
        });
    }
    let record = a
        .versions
        .iter()
        .filter_map(|v| {
            let s = ep(&v.from)?;
            let e = v.to.as_deref().and_then(ep).unwrap_or(to);
            let (_, tone) = version_label(v);
            let current = version_state(v) == VersionState::Current;
            Some(Bar {
                start: frac(s, from, to),
                end: frac(e, from, to),
                text: if current {
                    trf("believes: {text}", &[("text", v.text.clone())])
                } else {
                    trf("believed: {text}", &[("text", v.text.clone())])
                },
                tone: if current { a.status.tone() } else { tone },
                ended: v.to.is_some(),
            })
        })
        .collect();
    Lanes {
        from,
        to,
        today: frac(now, from, to),
        world,
        record,
        ticks: ticks(from, to),
    }
}

/// Month ticks when the axis is short, year ticks otherwise (at most ~12).
fn ticks(from: i64, to: i64) -> Vec<(f64, String)> {
    use gtk::glib::DateTime;
    let Ok(start) = DateTime::from_unix_utc(from) else {
        return Vec::new();
    };
    let span_days = (to - from) / 86_400;
    let mut out = Vec::new();
    if span_days <= 62 {
        // a short span (a new fact) may hold no month start: one tick a week ("07/12"), or a day when shorter
        let step = if span_days <= 14 { 86_400 } else { 7 * 86_400 };
        let mut t = (from / 86_400 + 1) * 86_400;
        while t <= to && out.len() < 16 {
            if let Ok(d) = DateTime::from_unix_local(t) {
                out.push((
                    frac(t, from, to),
                    d.format("%d/%m").map(|s| s.to_string()).unwrap_or_default(),
                ));
            }
            t += step;
        }
        return out;
    }
    if span_days <= 400 {
        let Ok(mut d) = DateTime::from_utc(start.year(), start.month(), 1, 0, 0, 0.0) else {
            return out;
        };
        while d.to_unix() <= to && out.len() < 16 {
            if d.to_unix() >= from {
                // the month's short name in the person's language (glib follows the locale GTK set)
                let name = d
                    .format("%b")
                    .map(|n| n.trim_end_matches('.').to_lowercase())
                    .unwrap_or_default();
                out.push((frac(d.to_unix(), from, to), name));
            }
            let Ok(n) = d.add_months(1) else { break };
            d = n;
        }
    } else {
        let step = ((span_days / 365) / 10 + 1) as i32;
        let mut y = start.year();
        while let Ok(d) = DateTime::from_utc(y, 1, 1, 0, 0, 0.0) {
            if d.to_unix() > to || out.len() > 16 {
                break;
            }
            if d.to_unix() >= from {
                out.push((frac(d.to_unix(), from, to), y.to_string()));
            }
            y += step;
        }
    }
    out
}

/// What was true in the world at `t` and what the engine believed at `t`, from the chain `show` returns.
/// `None` when the data does not say (no world validity, or `t` before every record).
pub fn at(a: &AssertionView, t: i64) -> (Option<String>, Option<String>) {
    let ep = crate::dates::epoch;
    let v = a.validity.clone().unwrap_or_default();
    let world = match (
        v.world_from.as_deref().and_then(ep),
        v.world_to.as_deref().and_then(ep),
    ) {
        (None, None) => None,
        (f, e) if f.is_none_or(|f| f <= t) && e.is_none_or(|e| t < e) => Some(a.text.clone()),
        _ => None,
    };
    let believed = a
        .versions
        .iter()
        .filter(|x| version_state(x) != VersionState::Newer)
        .find(|x| {
            ep(&x.from).is_some_and(|f| f <= t)
                && x.to.as_deref().and_then(ep).is_none_or(|e| t < e)
        })
        .map(|x| x.text.clone());
    (world, believed)
}

/// The vault path of a note an evidence was read from (`Projetos/Orla.md#^prazo` → `Projetos/Orla.md`); `None` for
/// any other source (a trace, an e-mail, something said).
fn note_path(e: &EvidenceView) -> Option<&str> {
    let from_vault = e.source_kind == "vault_block" || e.provenance.starts_with("vault");
    let path = e.reference.split('#').next().unwrap_or(&e.reference);
    (from_vault && !path.is_empty()).then_some(path)
}

/// The note a fact was read from, when `show` makes it certain: one `document:` relation and its evidence from one
/// vault note (the service numbers the note, `show` names it only through the evidence).
fn source_note(a: &AssertionView) -> Option<String> {
    let documents = a
        .relations
        .iter()
        .filter(|r| r.target.starts_with("document:"))
        .count();
    let mut notes: Vec<&str> = a.evidence_detail.iter().filter_map(note_path).collect();
    notes.sort_unstable();
    notes.dedup();
    match (documents, notes.as_slice()) {
        (1, [one]) => Some((*one).to_owned()),
        _ => None,
    }
}

/// The id `show` opens for the other end of a relation: `asr-…`, `ent-…` and `unit:N` as they come, the derivation
/// links' `assertion:asr-…` and `entity:ent-…` without their kind; `None` for what `show` does not open (a note's
/// number, an evidence).
pub fn openable(target: &str) -> Option<&str> {
    let id = target
        .strip_prefix("assertion:")
        .or_else(|| target.strip_prefix("entity:"))
        .unwrap_or(target);
    (id.starts_with("asr-") || id.starts_with("ent-") || id.starts_with("unit:")).then_some(id)
}

/// A node a relation of `a` points to, in words, never the service's number or id: a note by its vault path, an
/// entity or an assertion by what it is until its name arrives (the pages ask `show` for the names).
pub fn node_name(a: &AssertionView, target: &str) -> String {
    if target.starts_with("document:") {
        return match source_note(a) {
            Some(path) => trf("note {path}", &[("path", path)]),
            None => tr("a vault note").to_owned(),
        };
    }
    let id = openable(target).unwrap_or(target);
    if id.starts_with("ent-") {
        tr("an entity").to_owned()
    } else if id.starts_with("asr-") {
        tr("an assertion").to_owned()
    } else if id.starts_with("unit:") {
        tr("a text excerpt").to_owned()
    } else if id.starts_with("evidence:") {
        tr("a piece of evidence").to_owned()
    } else if id.starts_with("quarantine:") {
        tr("a quarantined excerpt").to_owned()
    } else {
        crate::explore::shown(target)
    }
}

/// The relation word of a fact in words: the engine's own links have names; any other predicate is the notes' own
/// word (`trabalha_em` reads "trabalha em").
pub fn predicate_label(p: &str) -> String {
    match p {
        "liga_a" => tr("links to").to_owned(),
        "relacionado_a" => tr("related to").to_owned(),
        other => crate::explore::shown(&other.replace('_', " ")),
    }
}

/// The "Why" header's line: how many pieces of evidence and steps the engine has for this belief.
pub fn why_line(a: &AssertionView) -> String {
    let derived = a.relations.iter().filter(|r| r.kind == "deriva_de").count();
    trf(
        "evidence: {evidence} · derivation steps: {derived}",
        &[
            ("evidence", a.evidence_detail.len().to_string()),
            ("derived", derived.to_string()),
        ],
    )
}

/// The sentence under the "Why" title, from the state (true for every fact the service returns).
pub fn why_text(a: &AssertionView) -> String {
    match a.status {
        Status::Confirmed => tr("You confirmed it: a person's action is the premise, not a sum of sources.").into(),
        Status::Hypothesis => tr("A hypothesis: the model inferred it, it has no direct evidence and it loses confidence without new evidence.").into(),
        Status::Fact if a.evidence_detail.is_empty() => tr("A fact without evidence of its own: it came from a request, not from a source.").into(),
        Status::Fact => tr("A fact with a source: what the evidence below says, weighed by where each piece came from.").into(),
        _ => tr("A record of what happened, not a claim about the world.").into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::explore::{AccountSource, Validity};

    fn fact() -> AssertionView {
        let mut a = AssertionView::bare("asr-2", "trabalha em Orla", Status::Fact, 0.86);
        a.validity = Some(Validity {
            world_from: Some("2024-03-01T00:00:00Z".into()),
            world_to: None,
            record_from: Some("2025-11-28T00:00:00Z".into()),
            record_to: None,
        });
        a.versions = vec![
            VersionView {
                id: "asr-1".into(),
                text: "trabalha na Pixel Norte".into(),
                from: "2025-04-01T00:00:00Z".into(),
                to: Some("2025-11-28T00:00:00Z".into()),
                why: "substituida".into(),
            },
            VersionView {
                id: "asr-2".into(),
                text: "trabalha em Orla".into(),
                from: "2025-11-28T00:00:00Z".into(),
                to: None,
                why: "vigente".into(),
            },
        ];
        a
    }

    #[test]
    fn a_new_fact_still_has_ticks_on_its_axis() {
        // 2026-12-03 to 2026-12-31: no month starts inside, one tick a week
        let from = 1_764_720_000;
        let t = ticks(from, from + 28 * 86_400);
        assert!(t.len() >= 3 && t.len() <= 5, "{t:?}");
        assert!(
            t.iter()
                .all(|(f, l)| (0.0..=1.0).contains(f) && l.len() == 5 && l.contains('/')),
            "{t:?}"
        );
    }

    #[test]
    fn the_lanes_place_every_dated_version_and_today() {
        let now = crate::dates::epoch("2026-11-26T00:00:00Z").unwrap();
        let l = lanes(&fact(), now);
        assert_eq!(l.world.len(), 1);
        assert_eq!(l.record.len(), 2);
        assert!(l.record[0].ended && !l.record[1].ended);
        assert!(l.record[0].start < l.record[1].start);
        assert!(l.today > l.record[1].start && l.today < 1.0);
        assert!(!l.ticks.is_empty());
        assert!(l.record[1].text.contains("Orla"));
        let mid = l.time(0.5);
        assert!((l.at(mid) - 0.5).abs() < 1e-6);
    }

    #[test]
    fn what_was_true_and_what_was_believed_come_from_the_chain() {
        let a = fact();
        let t = crate::dates::epoch("2025-06-01T00:00:00Z").unwrap();
        assert_eq!(
            at(&a, t),
            (
                Some("trabalha em Orla".into()),
                Some("trabalha na Pixel Norte".into())
            )
        );
        let before = crate::dates::epoch("2020-01-01T00:00:00Z").unwrap();
        assert_eq!(at(&a, before), (None, None));
        let mut bare = a.clone();
        bare.validity = None;
        assert_eq!(at(&bare, t).0, None, "no world validity: not guessed");
        assert!(holds_today(&a.versions[1]) && !holds_today(&a.versions[0]));
    }

    #[test]
    fn the_account_is_written_the_design_s_way_and_a_source_counts_once() {
        let src = |r: &str, w| AccountSource {
            reference: r.into(),
            weight: w,
            ..AccountSource::default()
        };
        let acc = Account {
            sources: vec![src("a", 0.8), src("b", 0.54), src("a", 0.5)],
            ..Account::default()
        };
        assert_eq!(product_text(&acc), "1 − (0,20 × 0,46)");
        assert_eq!(product_text(&Account::default()), "—");
        assert_eq!(
            span(Some("2026-11-18T12:00:00Z"), None),
            "since 18/11/2026 · no known end"
        );
        assert_eq!(relation_label("deriva_de"), "Derives from");
    }

    #[test]
    fn a_node_is_named_by_its_note_or_its_kind_never_by_the_service_s_number() {
        let mut a = fact();
        let rel = |kind: &str, target: &str| crate::explore::RelationView {
            kind: kind.into(),
            target: target.into(),
            ..Default::default()
        };
        a.relations = vec![rel("deriva_de", "document:3")];
        let ev = |reference: &str, kind: &str, provenance: &str| EvidenceView {
            reference: reference.into(),
            source_kind: kind.into(),
            provenance: provenance.into(),
            ..EvidenceView::default()
        };
        a.evidence_detail = vec![
            ev("Arquivo morto/Velho.md#^b1", "vault_block", "vault:own"),
            ev("Arquivo morto/Velho.md#^b2", "vault_block", "vault:own"),
            ev("trace:7f3a", "trace_span", "system"),
        ];
        assert_eq!(node_name(&a, "document:3"), "note Arquivo morto/Velho.md");
        // two notes: which one the number is cannot be told, so no path and no number
        a.evidence_detail
            .push(ev("Projetos/Orla.md", "vault_block", "vault:own"));
        assert_eq!(node_name(&a, "document:3"), "a vault note");
        a.evidence_detail.clear();
        assert_eq!(node_name(&a, "document:3"), "a vault note");
        for (target, words) in [
            ("ent-1", "an entity"),
            ("entity:ent-1", "an entity"),
            ("assertion:asr-9", "an assertion"),
            ("unit:12", "a text excerpt"),
            ("evidence:evi-4", "a piece of evidence"),
        ] {
            assert_eq!(node_name(&a, target), words, "{target}");
            assert!(!node_name(&a, target).chars().any(|c| c.is_ascii_digit()));
        }
        assert_eq!(openable("assertion:asr-9"), Some("asr-9"));
        assert_eq!(openable("entity:ent-1"), Some("ent-1"));
        assert_eq!(openable("unit:12"), Some("unit:12"));
        assert_eq!(openable("document:3"), None);
        assert_eq!(openable("evidence:evi-4"), None);
    }
}
