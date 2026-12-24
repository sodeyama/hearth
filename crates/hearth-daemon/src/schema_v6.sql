-- Places of the completions that an audit scores, as a JSON array (RFC-0006 §3.1). An
-- audit that began before this version scores all of them, which is what NULL means.
ALTER TABLE shards ADD COLUMN to_score TEXT;
