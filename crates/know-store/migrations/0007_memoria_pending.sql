-- Schema 7: the agent's old Memória (memoria.json) waits in the pending scope, in no agent's grant, until the person
-- says it herself (KalangoOS proposes it to her review queue once). Rows imported before this rule were in `pessoal`
-- or a space, in reach of the agents: they move now.
UPDATE assertions SET scope = 'pendente' WHERE id IN (SELECT assertion_id FROM memory_imports);
UPDATE units SET scope = 'pendente' WHERE id IN (SELECT unit_id FROM memory_imports WHERE unit_id IS NOT NULL);
UPDATE entities SET scope = 'pendente' WHERE kind = 'memoria' AND id LIKE 'ent-memoria-%';
-- And an imported memory's hash is keyed with the store's secret from now on (a plain hash of a text with a secret in
-- it lets anyone holding the database test guesses of the secret): the plain ones go, and the next import writes the
-- memories again with keyed ones.
UPDATE evidence SET source_sha256 = '' WHERE assertion_id IN (SELECT assertion_id FROM memory_imports);
UPDATE memory_imports SET content_sha = '';
-- (And `reclassify` in lib.rs, run with this version: what earlier versions indexed takes the current rules of
-- sensitivity — a note's place and properties, an excerpt's title, a link's ends — without waiting for its file to
-- change.)
