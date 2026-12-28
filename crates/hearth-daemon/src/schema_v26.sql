CREATE TABLE display_grants (
    id TEXT PRIMARY KEY,
    owner TEXT NOT NULL REFERENCES members(id),
    job TEXT NOT NULL REFERENCES jobs(id),
    viewer_key TEXT NOT NULL UNIQUE,
    fingerprint TEXT NOT NULL UNIQUE,
    alias TEXT NOT NULL,
    fields TEXT NOT NULL,
    issued_s INTEGER NOT NULL,
    expires_s INTEGER NOT NULL CHECK(expires_s-issued_s BETWEEN 1 AND 3600),
    revoked_s INTEGER,
    proof TEXT NOT NULL
) STRICT, WITHOUT ROWID;

CREATE INDEX active_displays ON display_grants(owner,expires_s)
    WHERE revoked_s IS NULL;
