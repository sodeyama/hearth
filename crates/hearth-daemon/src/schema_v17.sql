-- A peer chooses these IDs. A returned lease still occupies its ID.
-- Only a local member and a local quote can turn an entry into credit.
CREATE TABLE borrowed_leases (
    peer        TEXT NOT NULL,
    lease_id    TEXT NOT NULL,
    member_id   TEXT NOT NULL REFERENCES members(id),
    job_id      TEXT NOT NULL,
    shard_index INTEGER NOT NULL,
    runtime     TEXT NOT NULL,
    quoted_ncu  REAL NOT NULL CHECK (quoted_ncu > 0),
    expires_at  INTEGER NOT NULL,
    state       TEXT NOT NULL CHECK (state IN
        ('held', 'returned', 'delivered', 'refused', 'paid', 'unpaid', 'refuted')),
    receipt     TEXT,
    delivered_at INTEGER,
    PRIMARY KEY (peer, lease_id),
    CHECK ((state IN ('held', 'returned')) = (receipt IS NULL)),
    CHECK ((receipt IS NULL) = (delivered_at IS NULL))
) STRICT, WITHOUT ROWID;

CREATE INDEX borrowed_by_state ON borrowed_leases (peer, state, quoted_ncu);
CREATE INDEX borrowed_expiry ON borrowed_leases (expires_at) WHERE state = 'held';

-- Keep the cost of checking the limit independent of the number of past deliveries.
CREATE TABLE peer_credit (
    peer            TEXT PRIMARY KEY,
    delivered_ncu   REAL NOT NULL,
    written_off_ncu REAL NOT NULL
) STRICT, WITHOUT ROWID;
