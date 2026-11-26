-- Schema 2: the name index gets a content table keyed by rowid. In schema 1 `name_fts` kept the entity id as an
-- UNINDEXED column, so replacing or deleting an entity's names scanned the whole index (quadratic import time).

CREATE TABLE entity_names (
    rowid     INTEGER PRIMARY KEY,
    entity_id TEXT NOT NULL UNIQUE REFERENCES entities(id) ON DELETE CASCADE,
    names     TEXT NOT NULL
) STRICT;
INSERT INTO entity_names(entity_id, names)
    SELECT entity_id, name FROM name_fts WHERE entity_id IN (SELECT id FROM entities);
DROP TABLE name_fts;

CREATE VIRTUAL TABLE name_fts USING fts5(
    names,
    content = 'entity_names', content_rowid = 'rowid',
    tokenize = 'trigram'
);
INSERT INTO name_fts(name_fts, rank) VALUES ('secure-delete', 1);
INSERT INTO name_fts(name_fts) VALUES ('rebuild');

CREATE TRIGGER entity_names_ai AFTER INSERT ON entity_names BEGIN
    INSERT INTO name_fts(rowid, names) VALUES (new.rowid, new.names);
END;
CREATE TRIGGER entity_names_ad AFTER DELETE ON entity_names BEGIN
    INSERT INTO name_fts(name_fts, rowid, names) VALUES ('delete', old.rowid, old.names);
END;
CREATE TRIGGER entity_names_au AFTER UPDATE ON entity_names BEGIN
    INSERT INTO name_fts(name_fts, rowid, names) VALUES ('delete', old.rowid, old.names);
    INSERT INTO name_fts(rowid, names) VALUES (new.rowid, new.names);
END;
