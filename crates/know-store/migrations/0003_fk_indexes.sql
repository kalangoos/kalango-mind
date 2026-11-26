-- Schema 3: indexes on the foreign-key columns that had none. Without them every delete of an assertion scanned
-- all assertions (superseded_by), and every delete of an entity scanned documents and entities.

CREATE INDEX assertions_superseded ON assertions(superseded_by) WHERE superseded_by IS NOT NULL;
CREATE INDEX documents_entity ON documents(entity_id) WHERE entity_id IS NOT NULL;
CREATE INDEX entities_merged ON entities(merged_into) WHERE merged_into IS NOT NULL;
CREATE INDEX quarantine_document ON quarantine(document_id);
