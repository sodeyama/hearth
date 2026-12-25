-- Requests that the broker does not act on again, for as long as a copy could arrive
-- (RFC-0002 §7.1).
CREATE TABLE requests (
    sha256     TEXT PRIMARY KEY,
    signed_at  INTEGER NOT NULL,
    -- What a worker got who asked for a lease, as JSON. NULL if the broker refused.
    lease      TEXT,
    -- Who sent it, if its timestamp was too far ahead. These stay longer than the others,
    -- so each member has a limit.
    early_from TEXT
) STRICT, WITHOUT ROWID;
