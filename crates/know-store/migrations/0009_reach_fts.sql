-- Schema 9: what every agent may search, in an index of its own. An agent's search went through every excerpt that
-- held its words and only then dropped what it may not see: the time it took told how many hidden excerpts held them.
-- `reach_fts` holds only the excerpts in the person's own scope that are not sensitive (what every agent's grant
-- reaches); an agent searches there, and the rest of its grant (its own scope) one excerpt at a time
-- (`search::reachable`). Kept by triggers, as `text_fts` is, and wiped as it is when something is forgotten.
CREATE VIRTUAL TABLE reach_fts USING fts5(
    title, body,
    content = 'units', content_rowid = 'id',
    tokenize = 'unicode61 remove_diacritics 2'
);
INSERT INTO reach_fts(reach_fts, rank) VALUES ('secure-delete', 1);
INSERT INTO reach_fts(rowid, title, body)
    SELECT id, title, body FROM units WHERE scope = 'pessoal' AND sensitivity <= 1;

CREATE TRIGGER units_reach_ai AFTER INSERT ON units WHEN new.scope = 'pessoal' AND new.sensitivity <= 1 BEGIN
    INSERT INTO reach_fts(rowid, title, body) VALUES (new.id, new.title, new.body);
END;
CREATE TRIGGER units_reach_ad AFTER DELETE ON units WHEN old.scope = 'pessoal' AND old.sensitivity <= 1 BEGIN
    INSERT INTO reach_fts(reach_fts, rowid, title, body) VALUES ('delete', old.id, old.title, old.body);
END;
CREATE TRIGGER units_reach_au AFTER UPDATE ON units BEGIN
    INSERT INTO reach_fts(reach_fts, rowid, title, body)
        SELECT 'delete', old.id, old.title, old.body WHERE old.scope = 'pessoal' AND old.sensitivity <= 1;
    INSERT INTO reach_fts(rowid, title, body)
        SELECT new.id, new.title, new.body WHERE new.scope = 'pessoal' AND new.sensitivity <= 1;
END;

-- (an agent's search of names starts at the entities it may see and reaches their names by this)
CREATE INDEX IF NOT EXISTS entity_names_entity ON entity_names(entity_id);

-- (and what an agent's own requests look up, by key: a pass over the person's whole queue or quarantine would take
-- longer the more she holds, and the time would tell the agent how much)
CREATE INDEX IF NOT EXISTS reviews_agent ON reviews(json_extract(detail_json, '$.agente')) WHERE kind = 'fato';
CREATE INDEX IF NOT EXISTS reviews_key ON reviews(json_extract(detail_json, '$.chave')) WHERE kind = 'fato';
CREATE INDEX IF NOT EXISTS quarantine_source ON quarantine(source_ref);
CREATE INDEX IF NOT EXISTS quarantine_document ON quarantine(document_id);

-- (what an agent may ask about someone it sees, or of the confirmed facts, is found in the reach of its grant: the
-- scope and the sensitivity come right after the entity, so the facts about it it may not see are never gone through)
CREATE INDEX IF NOT EXISTS assertions_subject_reach ON assertions(subject_id, scope, sensitivity);
CREATE INDEX IF NOT EXISTS assertions_object_reach ON assertions(object_id, scope, sensitivity);
CREATE INDEX IF NOT EXISTS assertions_central ON assertions(scope, sensitivity, approved_ns)
    WHERE status = 'confirmed' AND taint = 0 AND retracted_ns IS NULL AND superseded_by IS NULL;
CREATE INDEX IF NOT EXISTS entities_reach ON entities(scope, sensitivity);
