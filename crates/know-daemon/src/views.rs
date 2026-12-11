//! The JSON the app's screens read (docs/TELAS-PEDIDOS-SERVICO.md). Every response built here carries
//! `"api": 1`; fields are only ever added to a version, never removed or retyped (a change that breaks a reader is
//! `api: 2` and a new command, not an edit). Every read takes the caller's [`ScopeFilter`]: the service passes the
//! person's, the tests pass an agent's.

use know_core::confidence::{self, EvidenceInput, Volatility};
use know_core::{Provenance, ScopeFilter, Status};
use know_store::{NodeRef, Store, StoredAssertion};
use serde_json::{json, Value};

/// Version of the JSON of the commands of the trilha S.
pub const API: u32 = 1;

/// Longest excerpt body a `show` returns (the rest is cut, and the answer says so).
pub const MAX_BODY_CHARS: usize = 65_536;

type Res<T> = Result<T, String>;

fn err<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

/// `2026-11-18T16:05:00Z` (UTC) for nanoseconds since the epoch.
pub fn rfc3339(ns: i64) -> String {
    let secs = ns.div_euclid(1_000_000_000);
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3_600,
        rem % 3_600 / 60,
        rem % 60
    )
}

fn when(ns: Option<i64>) -> Value {
    ns.map_or(Value::Null, |n| Value::String(rfc3339(n)))
}

fn clip(s: &str, max: usize) -> (String, bool) {
    match s.char_indices().nth(max) {
        Some((i, _)) => (s[..i].to_owned(), true),
        None => (s.to_owned(), false),
    }
}

/// The confirmation a pending "remember" request still waits for: only an untainted fact the person typed
/// (never pasted, never external) can be confirmed with the token. The single rule `confirmar` and every
/// `pode_confirmar` follow.
pub fn confirmable(
    st: &Store,
    kind: &str,
    state: &str,
    detail_json: &str,
    reference: &str,
) -> bool {
    if kind != "fato" || state != "pendente" {
        return false;
    }
    let detail: Value = serde_json::from_str(detail_json).unwrap_or_default();
    let clean = st
        .assertion(reference)
        .map(|a| a.taint.is_empty() && a.status == Status::Fact)
        .unwrap_or(false);
    detail["motivo"] == "lembrar" && clean
}

/// The pending review that waits on an assertion, if any: `(id, confirmable)`.
fn pending_review(st: &Store, assertion: &str) -> Res<Option<(String, bool)>> {
    let all = st.pending_reviews_for(assertion).map_err(err)?;
    let ok = all
        .iter()
        .any(|r| confirmable(st, &r.kind, &r.state, &r.detail_json, &r.reference));
    Ok(all.first().map(|r| (r.id.clone(), ok)))
}

/// The account of a confidence: the same pure function that wrote the number, with its inputs shown.
pub fn confidence_account(a: &StoredAssertion, now: i64) -> Value {
    let inputs: Vec<EvidenceInput> = a
        .evidence
        .iter()
        .map(|e| EvidenceInput {
            source_key: e.source_ref.clone(),
            provenance: e.provenance.parse().unwrap_or(Provenance::Unknown),
            support: e.support,
            age_ns: now - e.captured_ns,
        })
        .collect();
    let explained = confidence::confidence(&inputs, Volatility::Stable, 0.0, a.status);
    let mut best: std::collections::BTreeMap<&str, f64> = std::collections::BTreeMap::new();
    let fontes: Vec<Value> = inputs
        .iter()
        .map(|e| {
            let w = confidence::weight(e, Volatility::Stable);
            let slot = best.entry(e.source_key.as_str()).or_insert(0.0);
            *slot = slot.max(w);
            json!({
                "ref": e.source_key,
                "prior": e.provenance.prior(),
                "suporte": e.support,
                "decaimento": confidence::decay(e.age_ns, Volatility::Stable),
                "peso": w,
            })
        })
        .collect();
    let independentes = if best.is_empty() {
        0.0
    } else {
        1.0 - best.values().map(|w| 1.0 - w).product::<f64>()
    };
    let prior = inputs
        .iter()
        .map(|e| e.provenance.prior())
        .fold(None, |m: Option<f64>, p| Some(m.map_or(p, |m| m.max(p))));
    json!({
        "prior": prior,
        "fontes": fontes,
        "independentes": independentes,
        "contradicao": 0.0,
        "valor": explained.value,
        "armazenada": a.confidence,
        "confere": (explained.value - a.confidence).abs() < 1e-9,
        "passos": explained.steps,
        "formula": "peso(e) = prior(procedencia) × suporte × decaimento; confianca = 1 − Π(1 − peso) sobre fontes independentes (a mesma fonte conta uma vez); × (1 − 0,5 × maior contradição vigente); teto 0,85 para hipótese e 0,60 só com fontes externas",
    })
}

fn state_name(s: Status) -> &'static str {
    s.as_str()
}

/// One assertion, whole: evidence with its own provenance and taint, validity, versions, the account of the
/// confidence, relations, who confirmed, and whether the token flow can confirm it (`pode_confirmar`).
pub fn assertion_json(st: &Store, id: &str, filter: &ScopeFilter) -> Res<Value> {
    let node = NodeRef::Assertion(id.to_owned());
    if !st.node_visible(&node, filter).map_err(err)? {
        return Err(know_core::i18n::tr("Nothing found").into());
    }
    let a = st.assertion(id).map_err(err)?;
    let now = know_core::time::now_ns();
    let links = st.assertion_links(id, filter).map_err(err)?;
    let mut provenance: Vec<String> = a.evidence.iter().map(|e| e.provenance.clone()).collect();
    provenance.sort();
    provenance.dedup();
    let evidence: Vec<Value> = a
        .evidence
        .iter()
        .map(|e| {
            json!({
                "id": e.id,
                "ref": e.source_ref,
                "tipo_fonte": e.source_kind,
                "trecho": e.quote,
                "sha256": e.quote_sha256,
                "sha256_fonte": e.source_sha256,
                "atalho_hash": e.quote_sha256.chars().take(12).collect::<String>(),
                "procedencia": e.provenance,
                "peso": e.weight,
                "suporte": e.support,
                "taint": e.taint.names(),
                "capturado_em": rfc3339(e.captured_ns),
                "expira_em": when(e.expires_ns),
            })
        })
        .collect();
    // versions: what this one replaced, itself, and what replaced it
    let mut versions = Vec::new();
    for old in &links.supersedes {
        if let Ok(o) = st.assertion(old) {
            versions.push(json!({
                "id": o.id, "de": rfc3339(o.recorded_ns), "ate": when(o.retracted_ns.or(Some(a.recorded_ns))),
                "texto": o.text, "motivo": "substituida",
            }));
        }
    }
    versions.push(json!({
        "id": a.id, "de": rfc3339(a.recorded_ns), "ate": when(a.retracted_ns),
        "texto": a.text,
        "motivo": if a.retracted_ns.is_some() { "retratada" } else { "vigente" },
    }));
    if let Some(next) = &links.superseded_by {
        if let Ok(n) = st.assertion(next) {
            versions.push(json!({
                "id": n.id, "de": rfc3339(n.recorded_ns), "ate": when(n.retracted_ns),
                "texto": n.text, "motivo": "substitui",
            }));
        }
    }
    let mut relations = vec![json!({ "tipo": "sujeito", "id": a.subject_id })];
    if let Some(o) = &a.object_id {
        relations.push(json!({ "tipo": "objeto", "id": o }));
    }
    for s in &links.supersedes {
        relations.push(rel("substitui", s, st));
    }
    if let Some(s) = &links.superseded_by {
        relations.push(rel("substituida_por", s, st));
    }
    for (k, i) in links.derived_from.iter().chain(links.derives.iter()) {
        let kind = if links.derived_from.contains(&(k.clone(), i.clone())) {
            "deriva_de"
        } else {
            "origina"
        };
        relations.push(json!({ "tipo": kind, "no": format!("{k}:{i}") }));
    }
    let pending = pending_review(st, id)?;
    Ok(json!({
        "api": API,
        "id": a.id,
        "texto": a.text,
        "estado": state_name(a.status),
        "confianca": a.confidence,
        "taint": a.taint.names(),
        "procedencia": provenance,
        "evidencias": a.evidence.iter().map(|e| e.source_ref.clone()).collect::<Vec<_>>(),
        "evidencias_detalhe": evidence,
        "tipo": a.kind.as_str(),
        "predicado": a.predicate,
        "rotulo": a.label,
        "sujeito": a.subject_id,
        "escopo": a.scope,
        "sensibilidade": a.sensitivity.as_str(),
        "validade": {
            "mundo": { "de": when(a.valid_from), "ate": when(a.valid_to) },
            "registro": { "de": rfc3339(a.recorded_ns), "ate": when(a.retracted_ns) },
        },
        "versoes": versions,
        "confianca_conta": confidence_account(&a, now),
        "relacoes": relations,
        "confirmado_por": a.confirmed_by,
        "confirmado_em": when(a.approved_ns),
        "revisao": pending.as_ref().map(|p| p.0.clone()),
        "pode_confirmar": pending.as_ref().is_some_and(|p| p.1),
    }))
}

fn rel(kind: &str, id: &str, st: &Store) -> Value {
    match st.assertion(id) {
        Ok(a) => json!({
            "tipo": kind, "id": a.id, "texto": a.text, "estado": a.status.as_str(),
            "confianca": a.confidence, "taint": a.taint.names(),
        }),
        Err(_) => json!({ "tipo": kind, "id": id }),
    }
}

/// An entity with the assertions about it that the caller may see, its summary and what it inherits.
pub fn entity_json(st: &Store, id: &str, filter: &ScopeFilter) -> Res<Value> {
    let Some(o) = st.entity_overview(id, filter).map_err(err)? else {
        return Err(know_core::i18n::tr("Nothing found").into());
    };
    let e = st.entity(id).map_err(err)?.ok_or("entity")?;
    let mut asr = Vec::new();
    for aid in st.assertions_about(id).map_err(err)? {
        if st
            .node_visible(&NodeRef::Assertion(aid.clone()), filter)
            .map_err(err)?
        {
            asr.push(assertion_json(st, &aid, filter)?);
        }
    }
    Ok(json!({
        "api": API,
        "id": e.id, "nome": e.name, "tipo": e.kind, "aliases": e.aliases,
        "resumo": o.summary, "resumo_origem": o.summary_origin,
        "taint": o.taint.names(), "procedencia": o.provenance,
        "escopo": o.scope, "sensibilidade": o.sensitivity.as_str(),
        "atualizado_em": rfc3339(o.updated_ns),
        "afirmacoes": asr,
    }))
}

/// A note of a vault (its excerpts of quarantine are only counted: their text is for the person's own command).
pub fn document_json(st: &Store, id: i64, filter: &ScopeFilter) -> Res<Value> {
    if !st
        .node_visible(&NodeRef::Document(id), filter)
        .map_err(err)?
    {
        return Err(know_core::i18n::tr("Nothing found").into());
    }
    let d = st.document(id).map_err(err)?.ok_or("document")?;
    let mut asr = Vec::new();
    let mut entity = Value::Null;
    if let Some(eid) = &d.entity_id {
        if st
            .node_visible(&NodeRef::Entity(eid.clone()), filter)
            .map_err(err)?
        {
            entity = json!(eid);
            for aid in st.assertions_about(eid).map_err(err)? {
                if st
                    .node_visible(&NodeRef::Assertion(aid.clone()), filter)
                    .map_err(err)?
                {
                    asr.push(assertion_json(st, &aid, filter)?);
                }
            }
        }
    }
    Ok(json!({
        "api": API,
        "caminho": d.path, "tipo": d.kind, "procedencia": d.provenance, "taint": d.taint.names(),
        "marcas": d.flags, "entidade": entity, "afirmacoes": asr,
        "sha256": d.sha256, "sensibilidade": d.sensitivity.as_str(), "escritor": d.writer,
        "quarentena_itens": st.quarantine_count_for_document(id).map_err(err)?,
    }))
}

/// A text excerpt (`show unit:<id>`).
pub fn unit_json(st: &Store, id: i64, filter: &ScopeFilter) -> Res<Value> {
    let u = st
        .unit_detail(id, filter)
        .map_err(err)?
        .ok_or_else(|| know_core::i18n::tr("Nothing found").to_owned())?;
    let (body, cut) = clip(&u.body, MAX_BODY_CHARS);
    Ok(json!({
        "api": API,
        "unit_id": u.id, "caminho": u.document_path, "bloco": u.block_ref, "titulo": u.title,
        "trecho": body, "trecho_cortado": cut, "procedencia": u.provenance, "taint": u.taint.names(),
        "escopo": u.scope, "sensibilidade": u.sensitivity.as_str(), "em_fatos": u.in_facts,
        "criado_em": rfc3339(u.created_ns),
    }))
}

/// The plain-text face of a `show` JSON (what a terminal prints).
pub fn show_text(j: &Value) -> String {
    use know_core::i18n::tr;
    let s = |v: &Value| v.as_str().unwrap_or("").to_owned();
    let asr_line = |a: &Value| -> String {
        let state = match a["estado"].as_str() {
            Some("confirmed") => {
                know_core::i18n::trf("confirmed by {who}", &[("who", s(&a["confirmado_por"]))])
            }
            Some("fact") => tr("fact").to_owned(),
            Some("hypothesis") => know_core::i18n::trf(
                "hypothesis {c}",
                &[(
                    "c",
                    format!("{:.2}", a["confianca"].as_f64().unwrap_or(0.0)),
                )],
            ),
            _ => tr("record").to_owned(),
        };
        let ext = if a["taint"].as_array().is_some_and(|t| !t.is_empty()) {
            format!(" [{}]", tr("external, not verified"))
        } else {
            String::new()
        };
        let ev: Vec<String> = a["evidencias_detalhe"]
            .as_array()
            .map(|v| {
                v.iter()
                    .map(|e| format!("      ← {} ({})", s(&e["ref"]), s(&e["procedencia"])))
                    .collect()
            })
            .unwrap_or_default();
        format!(
            "  {} — {state} · {:.2}{ext}\n{}",
            s(&a["texto"]),
            a["confianca"].as_f64().unwrap_or(0.0),
            ev.join("\n")
        )
    };
    let list = |j: &Value| -> String {
        j["afirmacoes"]
            .as_array()
            .map(|v| v.iter().map(|a| asr_line(a) + "\n").collect::<String>())
            .unwrap_or_default()
    };
    if j.get("caminho").is_some() && j.get("unit_id").is_none() {
        let flags: Vec<String> = j["marcas"]
            .as_array()
            .map(|v| v.iter().map(&s).collect())
            .unwrap_or_default();
        format!(
            "{} ({}, {}, {})\n{}",
            s(&j["caminho"]),
            s(&j["tipo"]),
            s(&j["procedencia"]),
            if flags.is_empty() {
                "-".to_owned()
            } else {
                flags.join(", ")
            },
            list(j)
        )
        .trim_end()
        .to_owned()
    } else if j.get("unit_id").is_some() {
        format!("{}\n{}", s(&j["caminho"]), s(&j["trecho"]))
    } else if j.get("nome").is_some() {
        format!(
            "{} ({}) {}\n{}",
            s(&j["nome"]),
            s(&j["tipo"]),
            s(&j["id"]),
            list(j)
        )
        .trim_end()
        .to_owned()
    } else {
        asr_line(j)
    }
}

/// The nodes a neighbourhood starts from (see [`Store::graph_start`]), only when the caller may see what was named.
pub fn graph_start(st: &Store, node: &NodeRef, filter: &ScopeFilter) -> Res<Vec<String>> {
    let nothing = || -> String { know_core::i18n::tr("Nothing found").into() };
    if !st.node_visible(node, filter).map_err(err)? {
        return Err(nothing());
    }
    let ids = st.graph_start(node).map_err(err)?;
    if ids.is_empty() {
        return Err(nothing());
    }
    Ok(ids)
}

/// `neighbors --json`: one page of the neighbourhood (docs/TELAS-PEDIDOS-SERVICO.md, N7).
pub fn neighbors_json(
    target: &str,
    q: &know_store::graph::NeighborQuery,
    p: &know_store::graph::NeighborPage,
) -> Value {
    let nodes: Vec<Value> = p
        .nodes
        .iter()
        .map(|n| {
            json!({
                "id": n.id, "nome": n.name, "tipo": n.kind, "salto": n.hops,
                "estado": n.state.map(Status::as_str), "confianca": n.confidence, "via": n.via,
                "taint": n.taint.names(), "escopo": n.scope, "sensibilidade": n.sensitivity.as_str(),
                "grau": n.degree,
            })
        })
        .collect();
    let edges: Vec<Value> = p
        .edges
        .iter()
        .map(|e| {
            json!({
                "id": e.id, "de": e.from, "para": e.to, "predicado": e.predicate, "rotulo": e.label,
                "estado": e.state.as_str(), "confianca": e.confidence, "taint": e.taint.names(),
            })
        })
        .collect();
    json!({
        "api": API,
        "alvo": target,
        "inicio": p.start,
        "saltos": q.hops.clamp(1, know_store::graph::MAX_HOPS),
        "offset": q.offset.min(know_store::view::MAX_OFFSET),
        "limit": q.limit.clamp(1, know_store::graph::MAX_NODES),
        "max_arestas": q.max_edges.min(know_store::graph::MAX_EDGES),
        "predicados": q.predicates,
        "estados": q.states.iter().map(|s| s.as_str()).collect::<Vec<_>>(),
        "confianca_minima": q.min_confidence,
        "nos": nodes,
        "arestas": edges,
        "total": p.total,
        "total_aproximado": p.total_capped,
        "arestas_cortadas": p.edges_cut,
        "arestas_incompletas": p.edges_unread,
        "proximo": p.next_offset,
        "total_nos": p.graph_total,
    })
}

/// The text of `neighbors` for a terminal: each node indented by its hop, then each edge by name.
pub fn neighbors_text(p: &know_store::graph::NeighborPage) -> String {
    let mut out = String::new();
    let name = |id: &str| {
        p.nodes
            .iter()
            .find(|n| n.id == id)
            .map_or_else(|| id.to_owned(), |n| n.name.clone())
    };
    for n in &p.nodes {
        out.push_str(&format!(
            "{}● {} ({}) {}\n",
            "  ".repeat(usize::from(n.hops)),
            n.name,
            n.kind,
            n.id
        ));
    }
    for e in &p.edges {
        let what = e.label.clone().unwrap_or_else(|| e.predicate.clone());
        out.push_str(&format!(
            "{} —{what}→ {} [{} {:.2}]\n",
            name(&e.from),
            name(&e.to),
            e.state.as_str(),
            e.confidence
        ));
    }
    out.push_str(&know_core::i18n::trf(
        "{shown} of {total} nodes nearby",
        &[
            ("shown", p.nodes.len().to_string()),
            ("total", p.total.to_string()),
        ],
    ));
    out
}
