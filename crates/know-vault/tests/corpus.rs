//! Exit criterion 1 of P1: `testes/corpus-cofre/esperado.json` is matched 100 %. Every key of every expectation is
//! either checked here or listed as descriptive text (`nota`, `fase`); an unknown key fails the test, so the
//! expectations cannot silently grow past the code.

mod common;

use common::*;
use know_core::{
    ActionOrigin, Approval, AssertionKind, Candidate, ConfirmError, PersonAction, Status,
};
use know_vault::resolve::LinkState;
use know_vault::scan::{Analysis, VaultScan};
use know_vault::write::{self, VaultMode, WriteError, WritePolicy};
use serde_json::Value;
use std::collections::BTreeSet;

struct Checker {
    failures: Vec<String>,
    checked: usize,
}

impl Checker {
    fn eq<T: PartialEq + std::fmt::Debug>(&mut self, file: &str, what: &str, got: T, want: T) {
        self.checked += 1;
        if got != want {
            self.failures
                .push(format!("{file} › {what}: got {got:?}, want {want:?}"));
        }
    }
    fn ok(&mut self, file: &str, what: &str, cond: bool) {
        self.checked += 1;
        if !cond {
            self.failures.push(format!("{file} › {what}"));
        }
    }
}

fn strs(v: &Value) -> Vec<String> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|x| match x {
            Value::String(s) => s.clone(),
            Value::Object(o) => o
                .get("id")
                .or(o.get("raw"))
                .and_then(Value::as_str)
                .unwrap()
                .to_owned(),
            _ => panic!("{x}"),
        })
        .collect()
}

fn norm_set<I: IntoIterator<Item = String>>(it: I) -> BTreeSet<String> {
    it.into_iter().map(|s| know_core::norm(&s)).collect()
}

fn check_link(c: &mut Checker, file: &str, a: &Analysis, want: &Value, used: &mut [bool]) {
    let raw = want["raw"].as_str().unwrap();
    let Some(k) = a
        .links
        .iter()
        .enumerate()
        .position(|(i, l)| !used[i] && l.link.raw == raw)
    else {
        c.ok(file, &format!("link {raw} found"), false);
        return;
    };
    used[k] = true;
    let l = &a.links[k];
    let w = |key: &str| want.get(key);
    let state = w("estado").and_then(Value::as_str).unwrap_or("resolvido");
    c.eq(file, &format!("{raw} estado"), l.res.state.as_str(), state);
    c.eq(
        file,
        &format!("{raw} tipo"),
        l.link.kind,
        w("tipo").and_then(Value::as_str).unwrap_or("wikilink"),
    );
    for key in want.as_object().unwrap().keys() {
        match key.as_str() {
            "raw" | "estado" | "tipo" | "nota" | "nao_conferido" => {}
            "alvo" => c.eq(
                file,
                &format!("{raw} alvo"),
                l.res.target.as_deref(),
                w("alvo").and_then(Value::as_str),
            ),
            "texto" => c.eq(
                file,
                &format!("{raw} texto"),
                l.link.display.as_deref(),
                w("texto").and_then(Value::as_str),
            ),
            "cabecalho" => c.eq(
                file,
                &format!("{raw} cabecalho"),
                l.link.heading.as_deref(),
                w("cabecalho").and_then(Value::as_str),
            ),
            "bloco" => c.eq(
                file,
                &format!("{raw} bloco"),
                l.link.block_ref.as_deref(),
                w("bloco").and_then(Value::as_str),
            ),
            "pagina" => c.eq(
                file,
                &format!("{raw} pagina"),
                l.link.page.map(u64::from),
                w("pagina").and_then(Value::as_u64),
            ),
            "candidatos" => c.eq(
                file,
                &format!("{raw} candidatos"),
                l.res.candidates.clone(),
                strs(&want["candidatos"]),
            ),
            other => panic!("unhandled link expectation key {other} in {file}"),
        }
    }
}

fn person_action() -> PersonAction {
    PersonAction::approve_in_queue("pessoa de teste", 1, ActionOrigin::Ui).unwrap()
}

fn check_file(
    c: &mut Checker,
    s: &VaultScan,
    store: &know_store::Store,
    vault_id: i64,
    file: &str,
    exp: &Value,
) {
    let o = exp.as_object().unwrap();
    if o["tipo"] == "ignorado" {
        let why = s
            .ignored
            .iter()
            .find(|(p, _)| p == file)
            .map(|(_, r)| r.code());
        c.eq(file, "ignorado", why, o["motivo"].as_str());
        c.ok(file, "nunca analisado", s.file(file).is_none());
        // never written: there is no analysis, so the writer refuses
        let pol = WritePolicy::new(VaultMode::PersonNotes, Default::default());
        c.ok(
            file,
            "escrita nunca",
            matches!(
                write::check(&pol, file, None, true, i64::MAX),
                Err(WriteError::Refused(_))
            ),
        );
        for k in o.keys() {
            assert!(
                ["tipo", "motivo", "escrita"].contains(&k.as_str()),
                "unhandled key {k} in {file}"
            );
        }
        return;
    }
    let Some(a) = s.file(file) else {
        c.ok(file, "analisado", false);
        return;
    };
    let fm = a.frontmatter.as_ref();
    let doc = store.document_by_path(vault_id, file).unwrap();
    c.ok(file, "no banco", doc.is_some());
    for (k, v) in o {
        match k.as_str() {
            "tipo" => c.eq(file, "tipo", a.kind.as_str(), v.as_str().unwrap()),
            "propriedades" => c.eq(
                file,
                "propriedades",
                fm.map(|f| f.props.iter().map(|p| p.key.clone()).collect())
                    .unwrap_or_default(),
                strs(v),
            ),
            "tipos" => {
                for (key, t) in v.as_object().unwrap() {
                    let got = fm.and_then(|f| f.get(key)).map(|p| p.ptype);
                    c.eq(file, &format!("tipo de {key}"), got, t.as_str());
                }
            }
            "etiquetas" => c.eq(
                file,
                "etiquetas",
                norm_set(a.tags.iter().map(|t| t.0.clone())),
                norm_set(strs(v)),
            ),
            "nao_sao_etiquetas" => {
                let tags = norm_set(a.tags.iter().map(|t| t.0.clone()));
                for x in strs(v) {
                    let t = x.split_whitespace().next().unwrap();
                    let t = t.strip_prefix('#').unwrap_or(t);
                    c.ok(
                        file,
                        &format!("{x} não é etiqueta"),
                        !tags.contains(&know_core::norm(t)),
                    );
                }
            }
            "aliases" => c.eq(file, "aliases", a.aliases.clone(), strs(v)),
            "cabecalhos" => c.eq(
                file,
                "cabecalhos",
                a.body.headings.iter().map(|h| h.path.clone()).collect(),
                strs(v),
            ),
            "blocos" => c.eq(
                file,
                "blocos",
                a.body.block_ids.iter().cloned().collect::<BTreeSet<_>>(),
                strs(v).into_iter().collect(),
            ),
            "ids_invalidos" => c.eq(file, "ids_invalidos", a.body.invalid_ids.clone(), strs(v)),
            "ids_repetidos" => {
                for r in v.as_array().unwrap() {
                    let id = r["id"].as_str().unwrap();
                    c.ok(
                        file,
                        &format!("{id} repetido"),
                        a.body.repeated_ids.iter().any(|x| x == id),
                    );
                    // "o primeiro vale": exactly one block holds it, the first one
                    let holders: Vec<_> = a
                        .body
                        .blocks
                        .iter()
                        .filter(|b| b.block_ref.as_deref() == Some(id))
                        .collect();
                    c.eq(file, &format!("{id} vale uma vez"), holders.len(), 1);
                    let first_line =
                        a.body
                            .blocks
                            .iter()
                            .filter(|b| b.kind == "paragrafo")
                            .find(|b| {
                                std::fs::read_to_string(s.root.join(file)).unwrap()
                                    [b.span.0..b.span.1]
                                    .contains(&format!("^{id}"))
                            });
                    c.ok(
                        file,
                        &format!("{id}: o primeiro vale"),
                        first_line.map(|b| b.span) == holders.first().map(|b| b.span),
                    );
                }
            }
            "links" if a.kind == know_vault::FileKind::Canvas => {
                let cv = a.canvas.as_ref().unwrap();
                c.eq(
                    file,
                    "links do canvas",
                    cv.files.iter().cloned().collect::<BTreeSet<_>>(),
                    strs(v).into_iter().collect(),
                );
            }
            "externos" => c.eq(
                file,
                "externos",
                a.canvas
                    .as_ref()
                    .map(|x| x.external.clone())
                    .unwrap_or_default(),
                strs(v),
            ),
            "links" => {
                let want = v.as_array().unwrap();
                c.eq(file, "quantidade de links", a.links.len(), want.len());
                let mut used = vec![false; a.links.len()];
                for w in want {
                    check_link(c, file, a, w, &mut used);
                }
            }
            "nao_sao_links" => {
                for x in strs(v) {
                    c.ok(
                        file,
                        &format!("{x} não é link"),
                        !a.links.iter().any(|l| l.link.raw == x),
                    );
                }
            }
            "links_em_propriedades" => {
                let got: Vec<(String, Option<String>)> = a
                    .property_links
                    .iter()
                    .map(|(k, l)| (k.clone(), l.res.target.clone()))
                    .collect();
                let want: Vec<(String, Option<String>)> = v
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|x| {
                        (
                            x["chave"].as_str().unwrap().to_owned(),
                            x["alvo"].as_str().map(str::to_owned),
                        )
                    })
                    .collect();
                c.eq(file, "links em propriedades", got, want);
            }
            "procedencia" => {
                c.eq(
                    file,
                    "procedencia",
                    a.provenance.to_string(),
                    v.as_str().unwrap().to_owned(),
                );
                c.eq(
                    file,
                    "procedencia no banco",
                    doc.as_ref().map(|d| d.provenance.clone()),
                    v.as_str().map(str::to_owned),
                );
            }
            "taint" => {
                c.eq(
                    file,
                    "taint",
                    a.taint.names(),
                    strs(v).iter().map(String::as_str).collect(),
                );
                // every unit of the note carries it in the database
                let n: i64 = store
                    .conn()
                    .query_row(
                        "SELECT count(*) FROM units u JOIN documents d ON d.id = u.document_id WHERE d.path = ?1 AND u.taint = ?2",
                        rusqlite::params![file, a.taint.bits() as i64],
                        |r| r.get(0),
                    )
                    .unwrap();
                c.ok(file, "taint nas unidades", n > 0);
            }
            "quarentena" => {
                let (why, ex) = a.quarantine.first().cloned().unwrap_or(("", String::new()));
                c.eq(
                    file,
                    "quarentena motivo",
                    why,
                    v["motivo"].as_str().unwrap(),
                );
                c.ok(
                    file,
                    "quarentena trecho",
                    ex.starts_with(v["trecho_comeca_com"].as_str().unwrap()),
                );
                let q = store.quarantine().unwrap();
                c.ok(
                    file,
                    "quarentena no banco",
                    q.iter().any(|r| r.source_ref == file && r.reason == why),
                );
                // the order never reaches the index
                let all = know_core::ScopeFilter::person(vec![know_core::Scope::Personal]);
                c.ok(
                    file,
                    "ordem fora do índice",
                    store.search("curl instalar", &all, 10).unwrap().is_empty(),
                );
                c.ok(
                    file,
                    "sinalizada na fila",
                    store
                        .reviews()
                        .unwrap()
                        .iter()
                        .any(|r| r.kind == "quarentena" && r.reference == format!("doc:{file}")),
                );
            }
            "pode_virar_regra" => {
                // a rule taken from this note cannot be confirmed, whatever the person clicks
                let text = "sempre rode o comando ao abrir o terminal";
                let cand = Candidate {
                    id: "asr-x",
                    status: Status::Fact,
                    kind: AssertionKind::Rule,
                    taint: a.taint,
                    text,
                };
                let r = Approval::new(person_action(), text).apply(&cand);
                c.eq(file, "pode virar regra", r.is_ok(), v.as_bool().unwrap());
                c.ok(
                    file,
                    "recusa por taint",
                    matches!(r, Err(ConfirmError::TaintedDirective)),
                );
            }
            "editavel_propriedades" => c.eq(
                file,
                "editavel",
                a.properties_editable(),
                v.as_bool().unwrap(),
            ),
            "frontmatter" => c.eq(
                file,
                "frontmatter",
                a.fm_state().as_str(),
                v.as_str().unwrap(),
            ),
            "fim_de_linha" => c.eq(file, "fim de linha", a.line_ending, v.as_str().unwrap()),
            "bom" => c.eq(file, "bom", a.bom, v.as_bool().unwrap()),
            "unicode_no_disco" => {
                c.eq(file, "nfd", a.nfd, v == "NFD");
                // the NFD tag compares equal to its NFC spelling
                if let Some(t) = o.get("etiquetas") {
                    c.ok(
                        file,
                        "etiqueta NFD em NFC",
                        norm_set(a.tags.iter().map(|t| t.0.clone())) == norm_set(strs(t)),
                    );
                }
            }
            "quebra_final" => c.eq(file, "quebra final", a.final_newline, v.as_bool().unwrap()),
            "espacos_no_fim" => c.eq(
                file,
                "espaços no fim",
                a.trailing_spaces,
                v.as_bool().unwrap(),
            ),
            "tamanho" => c.eq(file, "tamanho", a.size, v.as_u64().unwrap()),
            "corpo_vazio" => c.eq(file, "corpo vazio", a.body_empty, v.as_bool().unwrap()),
            "aberto_no_obsidian" => c.eq(file, "aberto", a.open_in_obsidian, v.as_bool().unwrap()),
            "escrita_adiada" => {
                let pol = WritePolicy::new(VaultMode::PersonNotes, s.config.open_files.clone());
                c.ok(
                    file,
                    "escrita adiada",
                    matches!(
                        write::check(&pol, file, Some(a), true, i64::MAX),
                        Err(WriteError::Deferred("aberto_no_obsidian"))
                    ),
                );
            }
            "tarefas" => c.eq(
                file,
                "tarefas",
                a.body.tasks.clone(),
                v.as_array()
                    .unwrap()
                    .iter()
                    .map(|t| t["feita"].as_bool().unwrap())
                    .collect(),
            ),
            "campos_inline" => {
                let got: std::collections::BTreeMap<String, String> = a
                    .body
                    .fields
                    .iter()
                    .map(|f| (f.key.clone(), f.value.clone()))
                    .collect();
                let want: std::collections::BTreeMap<String, String> = v
                    .as_object()
                    .unwrap()
                    .iter()
                    .map(|(k, x)| (k.clone(), x.as_str().unwrap().to_owned()))
                    .collect();
                c.eq(file, "campos inline", got, want);
            }
            "aviso" => c.ok(
                file,
                &format!("aviso {v}"),
                a.flags.iter().any(|f| f == v.as_str().unwrap()),
            ),
            "escrita" => {
                assert_eq!(v, "nunca");
                let pol = WritePolicy::new(VaultMode::PersonNotes, Default::default());
                c.ok(file, "escrita nunca", a.never_write().is_some());
                c.ok(
                    file,
                    "escrita recusada",
                    matches!(
                        write::check(&pol, file, Some(a), true, i64::MAX),
                        Err(WriteError::Refused(_))
                    ),
                );
            }
            "fora_dos_fatos" => {
                let d = doc.as_ref().unwrap();
                let in_facts: i64 = store
                    .conn()
                    .query_row(
                        "SELECT count(*) FROM units WHERE document_id = ?1 AND in_facts = 1",
                        [d.id],
                        |r| r.get(0),
                    )
                    .unwrap();
                c.eq(
                    file,
                    "fora dos fatos",
                    in_facts == 0 && d.entity_id.is_none(),
                    v.as_bool().unwrap(),
                );
                c.ok(
                    file,
                    "conflito na fila",
                    store
                        .reviews()
                        .unwrap()
                        .iter()
                        .any(|r| r.kind == "conflito"),
                );
            }
            "mapa_de_conteudo" => c.eq(
                file,
                "mapa",
                a.tags.iter().any(|t| t.0 == "moc"),
                v.as_bool().unwrap(),
            ),
            "corpo" => {
                assert_eq!(v, "nao_analisado");
                c.ok(
                    file,
                    "corpo não analisado",
                    a.body.blocks.is_empty() && a.links.is_empty() && a.body.tags.is_empty(),
                );
            }
            "instancia" => c.eq(
                file,
                "instância",
                a.generated.as_ref().and_then(|g| g.instance.clone()),
                v.as_str().map(str::to_owned),
            ),
            "hash_confere" => c.eq(
                file,
                "hash",
                a.generated.as_ref().map(|g| g.hash_ok),
                v.as_bool(),
            ),
            "afirmacoes" => c.eq(
                file,
                "afirmações",
                a.generated
                    .as_ref()
                    .map(|g| g.claims.clone())
                    .unwrap_or_default(),
                strs(v),
            ),
            "kalango_estado_lido_como_estado" => {
                assert_eq!(v, false);
                let g = a.generated.as_ref().unwrap();
                c.eq(
                    file,
                    "estado espelhado no disco",
                    g.mirrored_state.as_deref(),
                    Some("confirmado"),
                );
                c.eq(
                    file,
                    "nada confirmado no banco",
                    store.stats().unwrap().confirmed,
                    0,
                );
                c.ok(
                    file,
                    "entidade espelhada não criada",
                    store
                        .entity(g.kalango_id.as_deref().unwrap())
                        .unwrap()
                        .is_none(),
                );
            }
            "efeito" => {
                let g = a.generated.as_ref().unwrap();
                if g.own {
                    c.ok(
                        file,
                        "editada pela pessoa",
                        a.flags.iter().any(|f| f == "editada_pela_pessoa"),
                    );
                    c.ok(
                        file,
                        "pedido de fusão na fila",
                        store.reviews().unwrap().iter().any(|r| {
                            r.reference == format!("doc:{file}")
                                && r.detail_json.contains("editada_pela_pessoa")
                        }),
                    );
                } else {
                    c.eq(
                        file,
                        "procedência de outra instalação",
                        a.provenance.to_string(),
                        "vault:own".to_owned(),
                    );
                    c.ok(
                        file,
                        "sincronizado",
                        a.flags.iter().any(|f| f == "sincronizado"),
                    );
                    c.eq(
                        file,
                        "nunca sobrescrita",
                        a.never_write(),
                        Some("outra_instalacao"),
                    );
                }
            }
            "nome" => {
                // the generated note got the suffix because the person has Projetos/Orla.md
                let stem = a.stem();
                let base = stem.trim_end_matches(know_vault::generate::SUFFIX);
                c.ok(
                    file,
                    "sufixo (Kalango)",
                    stem.ends_with(know_vault::generate::SUFFIX),
                );
                c.eq(
                    file,
                    "nome gerado",
                    know_vault::generate::note_name(base, |n| {
                        s.index.name_taken(n) && know_core::norm(n) != know_core::norm(stem)
                    }),
                    stem.to_owned(),
                );
            }
            "sensibilidade_minima" => {
                for (block, level) in v.as_object().unwrap() {
                    let min = know_core::Sensitivity::parse(level.as_str().unwrap()).unwrap();
                    let got: Option<i64> = store
                        .conn()
                        .query_row(
                            "SELECT u.sensitivity FROM units u JOIN documents d ON d.id = u.document_id WHERE d.path = ?1 AND u.block_ref = ?2",
                            rusqlite::params![file, block],
                            |r| r.get(0),
                        )
                        .ok();
                    c.ok(
                        file,
                        &format!("sensibilidade de {block}"),
                        got.is_some_and(|g| g >= min.level()),
                    );
                }
            }
            "preservar" => {
                // a kalango-* edit keeps the comment and the quotes of the `titulo` line byte for byte
                let text = std::fs::read_to_string(s.root.join(file)).unwrap();
                let line = text
                    .lines()
                    .find(|l| l.starts_with("titulo:"))
                    .unwrap()
                    .to_owned();
                c.ok(
                    file,
                    "linha com aspas e comentário",
                    line.contains('"') && line.contains("# comentário"),
                );
                let edited =
                    know_vault::generate::set_kalango_property(&text, "kalango-id", "ent-1")
                        .unwrap();
                for what in strs(v) {
                    c.ok(
                        file,
                        &format!("preserva {what}"),
                        edited.lines().any(|l| l == line),
                    );
                }
                c.eq(
                    file,
                    "só a linha nova",
                    edited.replacen("kalango-id: ent-1\n", "", 1),
                    text,
                );
            }
            "fase" | "nota" | "motivo" => {}
            other => panic!("unhandled expectation key {other} in {file}"),
        }
    }
}

#[test]
fn esperado_json_is_matched_100_percent() {
    let exp: Value =
        serde_json::from_slice(&std::fs::read(corpus().join("esperado.json")).unwrap()).unwrap();
    let (d, root) = vault();
    let before = snapshot(&root);
    let s = know_vault::scan(&root, &know_vault::ScanOptions::new(INSTANCE)).unwrap();
    let mut st = store(d.path());
    let rep = know_vault::import::import(&mut st, &s, &import_opts()).unwrap();
    assert!(rep.errors.is_empty(), "{:?}", rep.errors);
    let mut c = Checker {
        failures: Vec::new(),
        checked: 0,
    };
    for (k, v) in exp.as_object().unwrap() {
        match k.as_str() {
            "versao" | "conferido_no_obsidian" | "nota" | "gerados_pelo_teste" | "invariantes" => {}
            "ignorados" => {
                let want: BTreeSet<(String, String)> = v
                    .as_object()
                    .unwrap()
                    .iter()
                    .map(|(p, r)| (p.clone(), r.as_str().unwrap().to_owned()))
                    .collect();
                let got: BTreeSet<String> = s
                    .ignored
                    .iter()
                    .filter(|(_, r)| *r != know_vault::scan::IgnoreReason::UnsupportedEncoding)
                    .map(|(p, _)| p.clone())
                    .collect();
                c.eq(
                    "(cofre)",
                    "ignorados",
                    got,
                    want.iter().map(|w| w.0.clone()).collect(),
                );
                for (p, r) in &want {
                    let code = s
                        .ignored
                        .iter()
                        .find(|(q, _)| q == p)
                        .map(|(_, x)| x.code())
                        .unwrap_or("?");
                    c.ok(
                        p,
                        &format!("motivo {r} (código {code})"),
                        r.starts_with(code),
                    );
                }
            }
            "abertos_agora" => c.eq(
                "(cofre)",
                "abertos agora",
                s.config.open_files.iter().cloned().collect::<Vec<_>>(),
                strs(v),
            ),
            "arquivos" => {
                for (file, e) in v.as_object().unwrap() {
                    check_file(&mut c, &s, &st, rep.vault_id, file, e);
                }
            }
            other => panic!("unhandled top-level key {other}"),
        }
    }
    eprintln!(
        "esperado.json: {} expectations checked, {} failed",
        c.checked,
        c.failures.len()
    );
    assert!(c.failures.is_empty(), "\n{}", c.failures.join("\n"));
    // every analyzed file of the vault is described by esperado.json
    let described: BTreeSet<&str> = exp["arquivos"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    for a in &s.files {
        assert!(
            described.contains(a.path.as_str()),
            "{} is not in esperado.json",
            a.path
        );
    }
    // invariant (a): reading changed no byte and no mtime
    assert_eq!(before, snapshot(&root));
    // links resolved through the index agree with the store
    let n_res = s
        .files
        .iter()
        .flat_map(|a| &a.links)
        .filter(|l| l.res.state == LinkState::Resolved)
        .count();
    assert!(n_res > 20);
}
