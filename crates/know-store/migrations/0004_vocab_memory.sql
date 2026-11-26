-- Schema 4: the FTS vocabulary as a table (document frequency of each term, for the frequent-term ranking) and the
-- map of imported agent memories (memoria.json) to what they became, for idempotent re-imports.

CREATE VIRTUAL TABLE text_vocab USING fts5vocab(text_fts, row);

CREATE TABLE memory_imports (
    source_key   TEXT PRIMARY KEY,
    content_sha  TEXT NOT NULL,
    assertion_id TEXT NOT NULL REFERENCES assertions(id) ON DELETE CASCADE,
    unit_id      INTEGER REFERENCES units(id) ON DELETE SET NULL,
    imported_ns  INTEGER NOT NULL
) STRICT;
