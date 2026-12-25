-- Requests that the broker does not act on again, for as long as a copy could arrive
-- (RFC-0002 §7.1).
CREATE TABLE requests (
    sha256    TEXT PRIMARY KEY,
    signed_at INTEGER NOT NULL,
    -- What a worker got who asked for a lease, as JSON. NULL if the broker refused.
    lease     TEXT
) STRICT, WITHOUT ROWID;
