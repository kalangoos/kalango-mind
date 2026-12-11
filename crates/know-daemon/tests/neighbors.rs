//! `neighbors`: the graph's walk (docs/TELAS-PEDIDOS-SERVICO.md, N7). In-process on a temporary database with
//! invented data: the order of the walk, pages that add up to the whole neighbourhood, the limits, the caller's
//! scope (an agent never walks through what is not its own), what is not an edge, and the JSON contract.

use clap::Parser;
use know_core::model::{NewAssertion, NewEntity, Object, Predicate};
use know_core::{
    AssertionKind, Scope, ScopeFilter, Sensitivity, Status, Taint, Unconfirmed, Validity,
};
use know_daemon::commands::{self, Cli, Ctx};
use know_store::graph::{NeighborPage, NeighborQuery};
use know_store::Store;
use serde_json::Value;
use std::collections::HashSet;

struct Fx {
    _d: tempfile::TempDir,
    st: Store,
}

impl Fx {
    fn new() -> Self {
        let d = tempfile::tempdir().unwrap();
        let st = Store::open(&d.path().join("mind/mind.db")).unwrap();
        Fx { _d: d, st }
    }
    fn ent(&mut self, id: &str, name: &str, scope: Scope, sensitivity: Sensitivity) {
        self.st
            .tx(|tx| {
                tx.upsert_entity(
                    id,
                    &NewEntity {
                        kind: "pessoa".into(),
                        name: name.into(),
                        aliases: vec![],
                        scope,
                        sensitivity,
                        taint: Taint::NONE,
                        prov_rank: 1,
                    },
                )
            })
            .unwrap();
    }
    fn person_ent(&mut self, id: &str, name: &str) {
        self.ent(id, name, Scope::Personal, Sensitivity::Common);
    }
    /// An assertion `from` → `to` (an edge).
    fn edge(&mut self, from: &str, to: &str, status: Unconfirmed, scope: Scope) -> String {
        self.st
            .tx(|tx| {
                tx.insert_assertion(
                    &NewAssertion {
                        subject_id: from.into(),
                        predicate: Predicate::WorksOn,
                        label: None,
                        object: Object::Entity(to.into()),
                        text: format!("{from} → {to}"),
                        status,
                        kind: AssertionKind::Fact,
                        validity: Validity::recorded_now(),
                        scope,
                        sensitivity: Sensitivity::Common,
                        taint: Taint::NONE,
                    },
                    &[],
                    &[],
                )
            })
            .unwrap()
    }
    fn fact(&mut self, from: &str, to: &str) -> String {
        self.edge(from, to, Unconfirmed::Fact, Scope::Personal)
    }
    fn person(&self) -> ScopeFilter {
        ScopeFilter::person(self.st.all_scopes().unwrap())
    }
    fn walk(&self, start: &str, q: &NeighborQuery, f: &ScopeFilter) -> NeighborPage {
        self.st.neighbors(&[start.to_owned()], q, f).unwrap()
    }
    fn json(&mut self, args: &[&str]) -> Value {
        let mut a = vec!["kalango-mind", "--json"];
        a.extend_from_slice(args);
        let o = commands::execute(
            &Cli::try_parse_from(a).unwrap(),
            &mut self.st,
            &Ctx::served_person(),
        );
        assert!(o.ok, "{args:?}: {}", o.err);
        serde_json::from_str(&o.out).unwrap()
    }
    fn json_err(&mut self, args: &[&str]) -> String {
        let mut a = vec!["kalango-mind", "--json"];
        a.extend_from_slice(args);
        let o = commands::execute(
            &Cli::try_parse_from(a).unwrap(),
            &mut self.st,
            &Ctx::served_person(),
        );
        assert!(!o.ok, "{args:?} should fail: {}", o.out);
        o.err
    }
}

fn q(hops: u8, limit: usize) -> NeighborQuery {
    NeighborQuery {
        hops,
        limit,
        max_edges: 2_000,
        offset: 0,
        ..Default::default()
    }
}

fn ids(p: &NeighborPage) -> Vec<&str> {
    p.nodes.iter().map(|n| n.id.as_str()).collect()
}

/// a —fact— b —fact— d —fact— f, a —hypothesis— c —fact— e
fn chain() -> Fx {
    let mut f = Fx::new();
    for (id, name) in [
        ("ent-a", "Ana"),
        ("ent-b", "Bia"),
        ("ent-c", "Caio"),
        ("ent-d", "Davi"),
        ("ent-e", "Edu"),
        ("ent-f", "Fê"),
    ] {
        f.person_ent(id, name);
    }
    f.fact("ent-a", "ent-b");
    f.edge("ent-c", "ent-a", Unconfirmed::Hypothesis, Scope::Personal);
    f.fact("ent-b", "ent-d");
    f.fact("ent-c", "ent-e");
    f.fact("ent-d", "ent-f");
    f
}

#[test]
fn the_walk_goes_hop_by_hop_and_the_strongest_edge_comes_first() {
    let f = chain();
    let p = f.person();
    let one = f.walk("ent-a", &q(1, 50), &p);
    // b came by a fact, c by a hypothesis: b first, though "Caio" < "Bia" is false anyway; the state decides
    assert_eq!(ids(&one), ["ent-a", "ent-b", "ent-c"]);
    assert_eq!(one.start, ["ent-a"]);
    assert_eq!(one.nodes[1].hops, 1);
    assert_eq!(one.nodes[1].state, Some(Status::Fact));
    assert_eq!(one.nodes[2].state, Some(Status::Hypothesis));
    assert!(one.nodes[2].via.is_some());
    // the start takes the state of its strongest edge
    assert_eq!(one.nodes[0].state, Some(Status::Fact));
    assert_eq!(one.edges.len(), 2);
    assert_eq!(
        (one.total, one.next_offset, one.total_capped),
        (3, None, false)
    );
    assert_eq!(one.graph_total, 6);
    let two = f.walk("ent-a", &q(2, 50), &p);
    assert_eq!(ids(&two), ["ent-a", "ent-b", "ent-c", "ent-d", "ent-e"]);
    assert!(two.nodes[3..].iter().all(|n| n.hops == 2));
    let three = f.walk("ent-a", &q(3, 50), &p);
    assert_eq!(three.nodes.last().unwrap().id, "ent-f");
    assert_eq!(three.nodes.last().unwrap().hops, 3);
    // degrees count the edges of the walk
    let b = three.nodes.iter().find(|n| n.id == "ent-b").unwrap();
    assert_eq!(b.degree, 2);
}

#[test]
fn the_edges_between_two_nodes_of_the_last_hop_are_there() {
    let mut f = chain();
    // b and c are both one hop from a; an edge between them is part of the 1-hop picture
    f.fact("ent-b", "ent-c");
    let p = f.person();
    let one = f.walk("ent-a", &q(1, 50), &p);
    assert_eq!(one.edges.len(), 3, "{:?}", one.edges);
}

#[test]
fn a_layer_cut_by_the_exploration_cap_still_brings_the_edges_inside_it() {
    // a hub with one neighbour more than the cap leaves room for: the layer is cut, and the edge between two
    // neighbours that stayed is still read (the cut used to end the walk before the last pass)
    let mut f = Fx::new();
    let n = know_store::graph::EXPLORE_CAP;
    let ent = |name: String| NewEntity {
        kind: "pessoa".into(),
        name,
        aliases: vec![],
        scope: Scope::Personal,
        sensitivity: Sensitivity::Common,
        taint: Taint::NONE,
        prov_rank: 1,
    };
    let link = |from: &str, to: &str| NewAssertion {
        subject_id: from.into(),
        predicate: Predicate::WorksOn,
        label: None,
        object: Object::Entity(to.into()),
        text: format!("{from} → {to}"),
        status: Unconfirmed::Fact,
        kind: AssertionKind::Fact,
        validity: Validity::recorded_now(),
        scope: Scope::Personal,
        sensitivity: Sensitivity::Common,
        taint: Taint::NONE,
    };
    f.st.tx(|tx| {
        tx.upsert_entity("ent-hub", &ent("Hub".into()))?;
        for i in 0..n {
            let id = format!("ent-{i:05}");
            tx.upsert_entity(&id, &ent(format!("N{i:05}")))?;
            tx.insert_assertion(&link("ent-hub", &id), &[], &[])?;
        }
        tx.insert_assertion(&link("ent-00000", "ent-00001"), &[], &[])?;
        Ok(())
    })
    .unwrap();
    let p = f.person();
    let page = f.walk("ent-hub", &q(1, 50), &p);
    assert!(page.total_capped, "the cap was reached");
    assert_eq!(page.nodes[1].id, "ent-00000");
    assert!(
        page.edges
            .iter()
            .any(|e| e.from == "ent-00000" && e.to == "ent-00001"),
        "the edge inside the cut layer is missing"
    );
}

#[test]
fn pages_add_up_to_the_whole_neighbourhood_and_no_edge_comes_twice() {
    let mut f = Fx::new();
    f.person_ent("ent-hub", "Hub");
    for i in 0..40 {
        let id = format!("ent-n{i:02}");
        f.person_ent(&id, &format!("Nó {i:02}"));
        f.fact("ent-hub", &id);
        if i > 0 {
            // a ring around the hub, and a second layer
            f.fact(&id, &format!("ent-n{:02}", i - 1));
            let far = format!("ent-far{i:02}");
            f.person_ent(&far, &format!("Longe {i:02}"));
            f.fact(&id, &far);
        }
    }
    let p = f.person();
    let whole = f.walk("ent-hub", &q(2, 500), &p);
    assert_eq!(whole.total, 1 + 40 + 39);
    let mut nodes = Vec::new();
    let mut edges = Vec::new();
    let mut offset = 0;
    loop {
        let page = f.walk(
            "ent-hub",
            &NeighborQuery {
                hops: 2,
                limit: 7,
                max_edges: 2_000,
                offset,
                ..Default::default()
            },
            &p,
        );
        assert!(page.nodes.len() <= 7);
        // every edge of a page touches it and reaches back only to what came before
        let shown: HashSet<&str> = nodes
            .iter()
            .map(|n: &know_store::graph::GraphNode| n.id.as_str())
            .chain(ids(&page))
            .collect();
        for e in &page.edges {
            assert!(shown.contains(e.from.as_str()) && shown.contains(e.to.as_str()));
        }
        nodes.extend(page.nodes.clone());
        edges.extend(page.edges.clone());
        match page.next_offset {
            Some(n) => offset = n,
            None => break,
        }
    }
    assert_eq!(
        nodes.iter().map(|n| &n.id).collect::<Vec<_>>(),
        whole.nodes.iter().map(|n| &n.id).collect::<Vec<_>>()
    );
    let unique: HashSet<&str> = edges.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(unique.len(), edges.len(), "an edge came twice");
    let all: HashSet<&str> = whole.edges.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(unique, all);
}

#[test]
fn the_limits_are_clamped_and_cut_edges_are_counted() {
    let mut f = Fx::new();
    f.person_ent("ent-hub", "Hub");
    for i in 0..30 {
        let id = format!("ent-n{i:02}");
        f.person_ent(&id, &format!("Nó {i:02}"));
        f.fact("ent-hub", &id);
    }
    let p = f.person();
    let few = f.walk(
        "ent-hub",
        &NeighborQuery {
            hops: 1,
            limit: 50,
            max_edges: 10,
            offset: 0,
            ..Default::default()
        },
        &p,
    );
    assert_eq!((few.edges.len(), few.edges_cut), (10, 20));
    // hops 0 is one hop, 9 is three; a limit of 0 is one node, a huge one is the cap
    let z = f.walk(
        "ent-hub",
        &NeighborQuery {
            hops: 0,
            limit: 0,
            max_edges: 0,
            offset: 0,
            ..Default::default()
        },
        &p,
    );
    assert_eq!((z.nodes.len(), z.total, z.next_offset), (1, 31, Some(1)));
    assert!(z.edges.is_empty());
    let big = f.walk("ent-hub", &q(9, 1_000_000), &p);
    assert_eq!(big.nodes.len(), 31);
    // an offset past the end is an empty page that still says the total
    let past = f.walk(
        "ent-hub",
        &NeighborQuery {
            hops: 1,
            limit: 5,
            max_edges: 5,
            offset: 999,
            ..Default::default()
        },
        &p,
    );
    assert!(past.nodes.is_empty() && past.edges.is_empty());
    assert_eq!((past.total, past.next_offset), (31, None));
}

#[test]
fn an_agent_never_walks_through_what_is_not_its_own() {
    let mut f = Fx::new();
    let a = || Scope::Agent("a".into());
    let b = || Scope::Agent("b".into());
    f.ent("ent-a1", "Da A", a(), Sensitivity::Common);
    f.ent("ent-a2", "Também da A", a(), Sensitivity::Common);
    f.ent("ent-b", "Da B", b(), Sensitivity::Common);
    f.ent(
        "ent-secret",
        "Sensível",
        Scope::Personal,
        Sensitivity::Sensitive,
    );
    f.ent("ent-p", "Da pessoa", Scope::Personal, Sensitivity::Common);
    // a1 → b → a2: the only path from a1 to a2 goes through B's node
    f.edge("ent-a1", "ent-b", Unconfirmed::Fact, a());
    f.edge("ent-b", "ent-a2", Unconfirmed::Fact, a());
    // an assertion of B's between two of A's nodes is not A's edge
    f.edge("ent-a1", "ent-a2", Unconfirmed::Fact, b());
    // a sensitive node is past the default grant's ceiling, and nothing reaches past it
    f.edge("ent-a1", "ent-secret", Unconfirmed::Fact, a());
    f.edge("ent-secret", "ent-p", Unconfirmed::Fact, Scope::Personal);
    let fa = ScopeFilter::agent_default("a");
    let walk = f.walk("ent-a1", &q(3, 500), &fa);
    assert_eq!(ids(&walk), ["ent-a1"], "{:?}", walk.edges);
    assert!(walk.edges.is_empty());
    assert_eq!(walk.nodes[0].degree, 0);
    // a start the caller may not see is no walk at all
    let none = f.walk("ent-b", &q(1, 50), &fa);
    assert!(none.start.is_empty() && none.nodes.is_empty());
    // the person sees every path
    let all = f.walk("ent-a1", &q(3, 500), &f.person());
    let got: HashSet<&str> = ids(&all).into_iter().collect();
    assert_eq!(
        got,
        HashSet::from(["ent-a1", "ent-a2", "ent-b", "ent-secret", "ent-p"])
    );
    // agent b sees its node, not A's around it
    let fb = ScopeFilter::agent_default("b");
    let bw = f.walk("ent-b", &q(3, 500), &fb);
    assert_eq!(ids(&bw), ["ent-b"]);
    // the count of the whole graph is the caller's too
    assert_eq!(
        walk.graph_total, 3,
        "A's two nodes and the person's common one"
    );
}

#[test]
fn retracted_and_superseded_assertions_are_not_edges() {
    let mut f = chain();
    let gone = f.fact("ent-a", "ent-d");
    let old = f.fact("ent-a", "ent-e");
    let new = f.fact("ent-a", "ent-f");
    f.st.conn()
        .execute(
            "UPDATE assertions SET retracted_ns = 1 WHERE id = ?1",
            [&gone],
        )
        .unwrap();
    f.st.conn()
        .execute(
            "UPDATE assertions SET superseded_by = ?2 WHERE id = ?1",
            [&old, &new],
        )
        .unwrap();
    let one = f.walk("ent-a", &q(1, 50), &f.person());
    assert_eq!(ids(&one), ["ent-a", "ent-b", "ent-f", "ent-c"]);
    assert!(one.edges.iter().all(|e| e.id != gone && e.id != old));
}

#[test]
fn the_answer_has_the_documented_fields_and_starts_where_the_person_points() {
    let mut f = chain();
    let j = f.json(&["neighbors", "ent-a", "--hops", "2", "--limit", "3"]);
    for k in [
        "api",
        "alvo",
        "inicio",
        "saltos",
        "offset",
        "limit",
        "max_arestas",
        "nos",
        "arestas",
        "total",
        "total_aproximado",
        "arestas_cortadas",
        "arestas_incompletas",
        "proximo",
        "total_nos",
    ] {
        assert!(j.get(k).is_some(), "no {k}: {j}");
    }
    assert_eq!(j["api"], 1);
    assert_eq!(j["inicio"], serde_json::json!(["ent-a"]));
    assert_eq!(
        (j["saltos"].as_u64(), j["total"].as_u64()),
        (Some(2), Some(5))
    );
    assert_eq!(j["proximo"], 3);
    let n = &j["nos"][1];
    for k in [
        "id",
        "nome",
        "tipo",
        "salto",
        "estado",
        "confianca",
        "via",
        "taint",
        "escopo",
        "sensibilidade",
        "grau",
    ] {
        assert!(n.get(k).is_some(), "node without {k}: {n}");
    }
    assert_eq!(n["estado"], "fact");
    let e = &j["arestas"][0];
    for k in [
        "id",
        "de",
        "para",
        "predicado",
        "rotulo",
        "estado",
        "confianca",
        "taint",
    ] {
        assert!(e.get(k).is_some(), "edge without {k}: {e}");
    }
    assert_eq!(e["predicado"], "trabalha_em");
    // the next page carries on where this one stopped
    let next = f.json(&[
        "neighbors",
        "ent-a",
        "--hops",
        "2",
        "--limit",
        "3",
        "--offset",
        "3",
    ]);
    assert_eq!(next["nos"].as_array().unwrap().len(), 2);
    assert!(next["proximo"].is_null());
    // an assertion starts from both of its ends
    let asr: String =
        f.st.conn()
            .query_row(
                "SELECT id FROM assertions WHERE subject_id = 'ent-b' AND object_id = 'ent-d'",
                [],
                |r| r.get(0),
            )
            .unwrap();
    let j = f.json(&["neighbors", &asr]);
    assert_eq!(j["inicio"], serde_json::json!(["ent-b", "ent-d"]));
    assert_eq!(j["nos"][0]["salto"], 0);
    assert_eq!(j["nos"][1]["salto"], 0);
    // what is not there, and what is hostile, finds nothing
    let nothing = know_core::i18n::tr("Nothing found");
    assert!(f
        .json_err(&["neighbors", "ent-nao-existe"])
        .contains(nothing));
    assert!(f.json_err(&["neighbors", "ent-a\u{7}"]).contains(nothing));
    assert!(f
        .json_err(&["neighbors", &"x".repeat(5000)])
        .contains(nothing));
}

#[test]
fn a_note_starts_from_its_entity() {
    let mut f = Fx::new();
    let d = tempfile::tempdir().unwrap();
    let vault = d.path().join("cofre");
    std::fs::create_dir_all(vault.join("Pessoas")).unwrap();
    std::fs::write(
        vault.join("Pessoas/Rui Prado.md"),
        "# Rui Prado\n\nTrabalha com [[Olaria]].\n",
    )
    .unwrap();
    std::fs::write(vault.join("Olaria.md"), "# Olaria\n\nProjeto.\n").unwrap();
    let root = vault.to_str().unwrap().to_owned();
    f.json(&["vault", "import", &root]);
    let path = format!("{root}/Pessoas/Rui Prado.md");
    let j = f.json(&["neighbors", &path]);
    let names: Vec<&str> = j["nos"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n["nome"].as_str().unwrap())
        .collect();
    assert_eq!(names.len(), 2, "{j}");
    assert_eq!(j["arestas"][0]["predicado"], "liga_a");
    // the text answer names both ends
    let mut a = vec!["kalango-mind", "neighbors"];
    a.push(&path);
    let o = commands::execute(
        &Cli::try_parse_from(a).unwrap(),
        &mut f.st,
        &Ctx::served_person(),
    );
    assert!(o.ok, "{}", o.err);
    assert!(o.out.contains("Olaria"), "{}", o.out);
}

#[test]
fn the_persons_scopes_are_every_scope_in_the_database() {
    let mut f = Fx::new();
    let d = tempfile::tempdir().unwrap();
    let vault = d.path().join("cofre");
    std::fs::create_dir_all(&vault).unwrap();
    std::fs::write(vault.join("Nota.md"), "# Nota\n\nTexto.\n").unwrap();
    f.json(&["vault", "import", vault.to_str().unwrap()]);
    f.ent("ent-1", "Um", Scope::Agent("z".into()), Sensitivity::Common);
    f.ent(
        "ent-2",
        "Dois",
        Scope::Space("trabalho".into()),
        Sensitivity::Common,
    );
    f.ent("ent-3", "Três", Scope::Shared, Sensitivity::Common);
    // a scope that only an assertion has
    f.edge(
        "ent-1",
        "ent-2",
        Unconfirmed::Fact,
        Scope::Flow("f1".into()),
    );
    let skip = f.st.all_scopes().unwrap();
    let mut naive: Vec<Scope> = {
        let mut st = f
            .st
            .conn()
            .prepare("SELECT scope FROM units UNION SELECT scope FROM entities UNION SELECT scope FROM assertions")
            .unwrap();
        let rows = st.query_map([], |r| r.get::<_, String>(0)).unwrap();
        rows.map(|s| s.unwrap().parse().unwrap()).collect()
    };
    let mut got = skip.clone();
    got.sort();
    naive.sort();
    assert_eq!(got, naive);
    assert_eq!(got.len(), 5, "{got:?}");
    // an empty database has none
    assert!(Fx::new().st.all_scopes().unwrap().is_empty());
}

#[test]
fn the_edge_filters_choose_which_edges_the_walk_follows() {
    // a —fact 0,9— b —fact 0,3— d —fact 0,9— f, c —hypothesis 0,9— a, c —fact 0,9— e; a → b is "usa"
    let mut f = chain();
    f.st.conn()
        .execute_batch(
            "UPDATE assertions SET confidence = 0.9;
             UPDATE assertions SET confidence = 0.3 WHERE subject_id = 'ent-b' AND object_id = 'ent-d';
             UPDATE assertions SET predicate = 'usa' WHERE subject_id = 'ent-a' AND object_id = 'ent-b';",
        )
        .unwrap();
    let p = f.person();
    let walk = |f: &Fx, q: NeighborQuery| -> Vec<String> {
        let mut v: Vec<String> = f
            .walk("ent-a", &q, &p)
            .nodes
            .iter()
            .map(|n| n.id.clone())
            .collect();
        v.sort();
        v
    };
    let all = q(3, 50);
    assert_eq!(walk(&f, all.clone()).len(), 6);
    // by state: the hypothesis to c is not followed, so neither c nor e (reached only through it) come
    let facts = NeighborQuery {
        states: vec![Status::Fact],
        ..all.clone()
    };
    assert_eq!(walk(&f, facts), ["ent-a", "ent-b", "ent-d", "ent-f"]);
    // by confidence: b → d is too weak, so the walk stops at b on that side
    let sure = NeighborQuery {
        min_confidence: Some(0.5),
        ..all.clone()
    };
    assert_eq!(walk(&f, sure), ["ent-a", "ent-b", "ent-c", "ent-e"]);
    // by kind: only "usa", which is a → b
    let uses = NeighborQuery {
        predicates: vec!["usa".into()],
        ..all.clone()
    };
    let page = f.walk("ent-a", &uses, &p);
    assert_eq!(ids(&page), ["ent-a", "ent-b"]);
    assert!(page.edges.iter().all(|e| e.predicate == "usa"));
    // the start's own state comes from the edges that passed
    let hyp = NeighborQuery {
        states: vec![Status::Hypothesis],
        ..all.clone()
    };
    assert_eq!(
        f.walk("ent-a", &hyp, &p).nodes[0].state,
        Some(Status::Hypothesis)
    );

    // the command takes them, says them back, and refuses what is not a state or a confidence
    let j = f.json(&[
        "neighbors",
        "ent-a",
        "--hops",
        "3",
        "--status",
        "fact,confirmed",
        "--min-confidence",
        "0.5",
        "--predicate",
        "usa, trabalha_em",
    ]);
    assert_eq!(j["estados"], serde_json::json!(["fact", "confirmed"]));
    assert_eq!(j["predicados"], serde_json::json!(["usa", "trabalha_em"]));
    assert_eq!(j["confianca_minima"], 0.5);
    let mut got: Vec<&str> = j["nos"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n["id"].as_str().unwrap())
        .collect();
    got.sort();
    assert_eq!(got, ["ent-a", "ent-b"]);
    let plain = f.json(&["neighbors", "ent-a"]);
    assert_eq!(plain["estados"], serde_json::json!([]));
    assert!(plain["confianca_minima"].is_null());
    assert!(f
        .json_err(&["neighbors", "ent-a", "--status", "talvez"])
        .contains("talvez"));
    for bad in ["1.5", "-0.1", "NaN"] {
        let arg = format!("--min-confidence={bad}");
        assert!(!f.json_err(&["neighbors", "ent-a", &arg]).is_empty());
    }
}
