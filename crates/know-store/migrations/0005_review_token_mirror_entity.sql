-- Schema 5: the SHA-256 of the one-time confirmation token the service issued for a review (the token file only
-- delivers it to the person's session; this column is what a confirmation is checked against), and the entity a
-- generated mirror note shows, recorded when the engine writes it (forgetting the entity finds its mirror even if
-- the vault was never synced after the export).

ALTER TABLE reviews ADD COLUMN token_sha256 TEXT;
ALTER TABLE vault_writes ADD COLUMN entity_id TEXT;
CREATE INDEX vault_writes_entity ON vault_writes(entity_id) WHERE entity_id IS NOT NULL;
