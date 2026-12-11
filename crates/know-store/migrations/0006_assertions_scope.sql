-- Schema 6: an index on the scope of the assertions, for the list of every scope only. The person's filter lists
-- every scope in the database (`Store::all_scopes`) before each read; without it that list read all the assertions
-- (12 ms with 50 000 of them, on every search, show and neighbors). With it the list jumps from one scope to the next
-- (docs/DESEMPENHO.md).
-- It indexes the expression `scope || ''`, never the column: a plain index on `scope` is chosen by the planner for
-- `subject_id IN (…) AND scope IN (…)` (one scope looks as selective as one subject) and walks every assertion of
-- the scope instead of the subject's few (the neighbourhood went from 6 to 86 ms). Only `all_scopes` names the
-- expression, so no other query sees this index.

CREATE INDEX assertions_scope_key ON assertions(scope || '');
