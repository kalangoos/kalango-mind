-- Schema 8: a review about a note says which vault the note is in. Two vaults can hold a note at the same path, and
-- reading one of them must not take the other's reviews. The earlier reviews get the vault when only one vault
-- has a note (or a mirror the engine wrote) at that path; the rest stay without one and every vault's note may take them.
ALTER TABLE reviews ADD COLUMN vault_id INTEGER;
CREATE INDEX reviews_ref_vault ON reviews(ref, vault_id);
UPDATE reviews SET vault_id = coalesce(
        (SELECT min(d.vault_id) FROM documents d WHERE 'doc:' || d.path = reviews.ref),
        (SELECT min(w.vault_id) FROM vault_writes w WHERE 'doc:' || w.path = reviews.ref))
  WHERE ref LIKE 'doc:%'
    AND (SELECT count(DISTINCT v) FROM (
            SELECT d.vault_id AS v, 'doc:' || d.path AS r FROM documents d
            UNION ALL SELECT w.vault_id, 'doc:' || w.path FROM vault_writes w) WHERE r = reviews.ref) = 1;
