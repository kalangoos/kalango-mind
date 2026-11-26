-- Kalango Mind, schema 1 (docs/PLANO.md §6.7 and docs/OBSIDIAN.md §6).
-- Times are nanoseconds since the epoch (UTC). Taint is the Train's 6-bit mask. Sensitivity: 0 comum, 1 pessoal,
-- 2 sensivel (segredo is never stored).

CREATE TABLE meta (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
) STRICT;

CREATE TABLE entities (
    id             TEXT PRIMARY KEY,
    kind           TEXT NOT NULL,
    name           TEXT NOT NULL,
    summary        TEXT,
    summary_origin TEXT,
    scope          TEXT NOT NULL,
    sensitivity    INTEGER NOT NULL CHECK (sensitivity BETWEEN 0 AND 2),
    taint          INTEGER NOT NULL DEFAULT 0 CHECK (taint BETWEEN 0 AND 63),
    prov_rank      INTEGER NOT NULL,
    merged_into    TEXT REFERENCES entities(id) ON DELETE SET NULL,
    created_ns     INTEGER NOT NULL,
    updated_ns     INTEGER NOT NULL
) STRICT;
CREATE INDEX entities_scope ON entities(scope);

CREATE TABLE aliases (
    entity_id TEXT NOT NULL REFERENCES entities(id) ON DELETE CASCADE,
    alias     TEXT NOT NULL,
    norm      TEXT NOT NULL,
    PRIMARY KEY (entity_id, norm)
) STRICT;
CREATE INDEX aliases_norm ON aliases(norm);

-- Status 'confirmed' only with a proof, and never for a tainted item of a kind that directs agents (§6.2 rule 3).
-- The proof itself is revalidated on read-back by know_core::ApprovalProof::revalidate.
CREATE TABLE assertions (
    id            TEXT PRIMARY KEY,
    subject_id    TEXT NOT NULL REFERENCES entities(id) ON DELETE CASCADE,
    predicate     TEXT NOT NULL,
    label         TEXT,
    object_id     TEXT REFERENCES entities(id) ON DELETE CASCADE,
    object_value  TEXT,
    text          TEXT NOT NULL,
    status        TEXT NOT NULL CHECK (status IN ('record', 'fact', 'hypothesis', 'confirmed')),
    confidence    REAL NOT NULL CHECK (confidence BETWEEN 0 AND 1),
    valid_from    INTEGER,
    valid_to      INTEGER,
    recorded_ns   INTEGER NOT NULL,
    retracted_ns  INTEGER,
    superseded_by TEXT REFERENCES assertions(id) ON DELETE SET NULL,
    scope         TEXT NOT NULL,
    sensitivity   INTEGER NOT NULL CHECK (sensitivity BETWEEN 0 AND 2),
    taint         INTEGER NOT NULL DEFAULT 0 CHECK (taint BETWEEN 0 AND 63),
    kind          TEXT NOT NULL,
    approved_ns   INTEGER,
    approval_json TEXT,
    CHECK (status <> 'confirmed' OR (approved_ns IS NOT NULL AND approval_json IS NOT NULL)),
    CHECK (status = 'confirmed' OR (approved_ns IS NULL AND approval_json IS NULL)),
    CHECK (NOT (status = 'confirmed' AND taint <> 0 AND kind IN ('rule', 'preference', 'procedure', 'lesson'))),
    CHECK (NOT (status = 'confirmed' AND kind = 'episode'))
) STRICT;
CREATE INDEX assertions_subject ON assertions(subject_id);
CREATE INDEX assertions_object ON assertions(object_id);
CREATE INDEX assertions_status ON assertions(status);

CREATE TABLE evidence (
    id            TEXT PRIMARY KEY,
    assertion_id  TEXT NOT NULL REFERENCES assertions(id) ON DELETE CASCADE,
    source_kind   TEXT NOT NULL,
    source_ref    TEXT NOT NULL,
    quote         TEXT NOT NULL,
    quote_sha256  TEXT NOT NULL,
    source_sha256 TEXT NOT NULL,
    provenance    TEXT NOT NULL,
    taint         INTEGER NOT NULL DEFAULT 0 CHECK (taint BETWEEN 0 AND 63),
    captured_ns   INTEGER NOT NULL,
    expires_ns    INTEGER,
    support       REAL NOT NULL,
    weight        REAL NOT NULL
) STRICT;
CREATE INDEX evidence_assertion ON evidence(assertion_id);

-- DAG of derivations: the base of "por quê?" and of the forgetting cascade.
CREATE TABLE derivations (
    child_kind  TEXT NOT NULL,
    child_id    TEXT NOT NULL,
    parent_kind TEXT NOT NULL,
    parent_id   TEXT NOT NULL,
    PRIMARY KEY (child_kind, child_id, parent_kind, parent_id)
) STRICT, WITHOUT ROWID;
CREATE INDEX derivations_parent ON derivations(parent_kind, parent_id);

CREATE TABLE episodes (
    id           TEXT PRIMARY KEY,
    trace_id     TEXT NOT NULL,
    session_id   TEXT,
    agent_id     TEXT,
    start_ns     INTEGER NOT NULL,
    end_ns       INTEGER,
    summary      TEXT,
    outcome      TEXT,
    signals_json TEXT,
    taint        INTEGER NOT NULL DEFAULT 0,
    scope        TEXT NOT NULL
) STRICT;

CREATE TABLE vaults (
    id           INTEGER PRIMARY KEY,
    root         TEXT NOT NULL UNIQUE,
    instance_id  TEXT NOT NULL,
    config_json  TEXT NOT NULL,
    mode         TEXT NOT NULL CHECK (mode IN ('leitura', 'pasta_kalango', 'notas_da_pessoa')),
    last_scan_ns INTEGER
) STRICT;

CREATE TABLE documents (
    id                INTEGER PRIMARY KEY,
    vault_id          INTEGER NOT NULL REFERENCES vaults(id) ON DELETE CASCADE,
    path              TEXT NOT NULL,
    path_norm         TEXT NOT NULL,
    inode             INTEGER NOT NULL,
    size              INTEGER NOT NULL,
    mtime_ns          INTEGER NOT NULL,
    sha256            TEXT NOT NULL,
    line_ending       TEXT NOT NULL CHECK (line_ending IN ('lf', 'crlf', 'misto')),
    bom               INTEGER NOT NULL,
    final_newline     INTEGER NOT NULL,
    frontmatter_state TEXT NOT NULL CHECK (frontmatter_state IN ('ok', 'ausente', 'aberto', 'nao_editavel')),
    kind              TEXT NOT NULL CHECK (kind IN ('nota', 'gerada', 'anexo', 'canvas', 'excalidraw', 'copia_de_conflito')),
    provenance        TEXT NOT NULL,
    writer            TEXT NOT NULL,
    taint             INTEGER NOT NULL DEFAULT 0 CHECK (taint BETWEEN 0 AND 63),
    scope             TEXT NOT NULL,
    sensitivity       INTEGER NOT NULL CHECK (sensitivity BETWEEN 0 AND 2),
    flags_json        TEXT NOT NULL DEFAULT '[]',
    entity_id         TEXT REFERENCES entities(id) ON DELETE SET NULL,
    UNIQUE (vault_id, path)
) STRICT;
CREATE INDEX documents_norm ON documents(vault_id, path_norm);

CREATE TABLE properties (
    document_id INTEGER NOT NULL REFERENCES documents(id) ON DELETE CASCADE,
    key         TEXT NOT NULL,
    ord         INTEGER NOT NULL,
    type        TEXT NOT NULL,
    value_json  TEXT NOT NULL,
    span_start  INTEGER NOT NULL,
    span_end    INTEGER NOT NULL,
    PRIMARY KEY (document_id, ord)
) STRICT;

CREATE TABLE blocks (
    id           INTEGER PRIMARY KEY,
    document_id  INTEGER NOT NULL REFERENCES documents(id) ON DELETE CASCADE,
    block_ref    TEXT,
    heading_path TEXT NOT NULL,
    kind         TEXT NOT NULL,
    span_start   INTEGER NOT NULL,
    span_end     INTEGER NOT NULL,
    sha256       TEXT NOT NULL
) STRICT;
CREATE INDEX blocks_document ON blocks(document_id);

CREATE TABLE links (
    id            INTEGER PRIMARY KEY,
    from_document INTEGER NOT NULL REFERENCES documents(id) ON DELETE CASCADE,
    from_block    INTEGER,
    raw           TEXT NOT NULL,
    kind          TEXT NOT NULL CHECK (kind IN ('wikilink', 'embed', 'markdown', 'externo')),
    target_path   TEXT,
    heading       TEXT,
    block_ref     TEXT,
    display       TEXT,
    state         TEXT NOT NULL CHECK (state IN ('resolvido', 'ambiguo', 'nao_resolvido', 'quebrado_por_caractere')),
    span_start    INTEGER NOT NULL,
    span_end      INTEGER NOT NULL
) STRICT;
CREATE INDEX links_from ON links(from_document);
CREATE INDEX links_target ON links(target_path);

CREATE TABLE tags (
    document_id INTEGER NOT NULL REFERENCES documents(id) ON DELETE CASCADE,
    tag         TEXT NOT NULL,
    tag_norm    TEXT NOT NULL,
    source      TEXT NOT NULL CHECK (source IN ('propriedade', 'inline')),
    span_start  INTEGER
) STRICT;
CREATE INDEX tags_document ON tags(document_id);
CREATE INDEX tags_norm ON tags(tag_norm);

-- What the engine wrote last in a generated note (zstd): the base of the three-way merge.
CREATE TABLE vault_writes (
    vault_id    INTEGER NOT NULL REFERENCES vaults(id) ON DELETE CASCADE,
    path        TEXT NOT NULL,
    base_sha256 TEXT NOT NULL,
    base_blob   BLOB NOT NULL,
    written_ns  INTEGER NOT NULL,
    PRIMARY KEY (vault_id, path)
) STRICT;

-- Text units (one per block of a note, or a statement): what FTS indexes.
CREATE TABLE units (
    id          INTEGER PRIMARY KEY,
    document_id INTEGER REFERENCES documents(id) ON DELETE CASCADE,
    block_ref   TEXT,
    title       TEXT NOT NULL,
    body        TEXT NOT NULL,
    scope       TEXT NOT NULL,
    sensitivity INTEGER NOT NULL CHECK (sensitivity BETWEEN 0 AND 2),
    taint       INTEGER NOT NULL DEFAULT 0 CHECK (taint BETWEEN 0 AND 63),
    provenance  TEXT NOT NULL,
    in_facts    INTEGER NOT NULL DEFAULT 1,
    span_start  INTEGER,
    span_end    INTEGER,
    created_ns  INTEGER NOT NULL
) STRICT;
CREATE INDEX units_document ON units(document_id);
CREATE INDEX units_scope ON units(scope, sensitivity);

-- FTS5 over units (external content) and over entity names (trigram), both with secure-delete so a deleted
-- term leaves the index pages at once (§5.3, §14.9).
CREATE VIRTUAL TABLE text_fts USING fts5(
    title, body,
    content = 'units', content_rowid = 'id',
    tokenize = 'unicode61 remove_diacritics 2'
);
INSERT INTO text_fts(text_fts, rank) VALUES ('secure-delete', 1);

CREATE TRIGGER units_ai AFTER INSERT ON units BEGIN
    INSERT INTO text_fts(rowid, title, body) VALUES (new.id, new.title, new.body);
END;
CREATE TRIGGER units_ad AFTER DELETE ON units BEGIN
    INSERT INTO text_fts(text_fts, rowid, title, body) VALUES ('delete', old.id, old.title, old.body);
END;
CREATE TRIGGER units_au AFTER UPDATE ON units BEGIN
    INSERT INTO text_fts(text_fts, rowid, title, body) VALUES ('delete', old.id, old.title, old.body);
    INSERT INTO text_fts(rowid, title, body) VALUES (new.id, new.title, new.body);
END;

CREATE VIRTUAL TABLE name_fts USING fts5(entity_id UNINDEXED, name, tokenize = 'trigram');
INSERT INTO name_fts(name_fts, rank) VALUES ('secure-delete', 1);

CREATE TABLE reviews (
    id          TEXT PRIMARY KEY,
    kind        TEXT NOT NULL,
    ref         TEXT NOT NULL,
    detail_json TEXT NOT NULL DEFAULT '{}',
    state       TEXT NOT NULL DEFAULT 'pendente',
    created_ns  INTEGER NOT NULL,
    decided_ns  INTEGER,
    decision    TEXT
) STRICT;
CREATE INDEX reviews_ref ON reviews(ref);

-- Excerpt kept in clear: the decision of 2026-11-26 dropped app-level encryption (disk encryption + protected
-- folder instead); only the person sees this table (no tool reads it).
CREATE TABLE quarantine (
    id             TEXT PRIMARY KEY,
    document_id    INTEGER REFERENCES documents(id) ON DELETE CASCADE,
    source_ref     TEXT NOT NULL,
    reason         TEXT NOT NULL CHECK (reason IN ('ordem_escondida', 'envenenado')),
    excerpt_sha256 TEXT NOT NULL,
    excerpt        TEXT NOT NULL,
    created_ns     INTEGER NOT NULL
) STRICT;

-- No content: stops relearning what was forgotten or rejected.
CREATE TABLE tombstones (
    key_sha256 TEXT PRIMARY KEY,
    kind       TEXT NOT NULL,
    created_ns INTEGER NOT NULL
) STRICT;

CREATE TABLE grants (
    agent_id        TEXT NOT NULL,
    scope           TEXT NOT NULL,
    mode            TEXT NOT NULL CHECK (mode IN ('read', 'propose')),
    max_sensitivity INTEGER NOT NULL,
    PRIMARY KEY (agent_id, scope, mode)
) STRICT;

CREATE TABLE context_log (
    turn_trace_id TEXT NOT NULL,
    agent_id      TEXT NOT NULL,
    items_json    TEXT NOT NULL,
    created_ns    INTEGER NOT NULL
) STRICT;
CREATE INDEX context_log_created ON context_log(created_ns);
