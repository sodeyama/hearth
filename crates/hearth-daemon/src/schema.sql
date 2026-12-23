-- Times are Unix milliseconds. Amounts are NCU.

CREATE TABLE members (
    id          TEXT PRIMARY KEY,
    handle      TEXT NOT NULL UNIQUE,
    public_key  TEXT NOT NULL UNIQUE,
    ncu         REAL NOT NULL,
    updated_at  INTEGER NOT NULL,
    suspended   INTEGER NOT NULL,
    reliability REAL NOT NULL
) STRICT;

CREATE TABLE jobs (
    id              TEXT PRIMARY KEY,
    requester_id    TEXT NOT NULL REFERENCES members (id),
    manifest        TEXT NOT NULL,
    signature       TEXT NOT NULL,
    submitted_at    INTEGER NOT NULL,
    cancelled       INTEGER NOT NULL DEFAULT 0,
    closed_at       INTEGER,
    artifact_sha256 TEXT
) STRICT;

CREATE TABLE shards (
    job_id           TEXT NOT NULL REFERENCES jobs (id),
    shard_index      INTEGER NOT NULL,
    -- What the shard is waiting for, or how it ended.
    phase            TEXT NOT NULL
        CHECK (phase IN ('primary', 'audit', 'tie_break', 'verified', 'failed')),
    failed_attempts  INTEGER NOT NULL DEFAULT 0,
    -- Set while only one runtime can check the primary result.
    required_runtime TEXT,
    -- When to stop waiting for an auditor or tie-breaker.
    window_ends_at   INTEGER,
    audited          INTEGER NOT NULL DEFAULT 0,
    output_sha256    TEXT,
    PRIMARY KEY (job_id, shard_index)
) STRICT, WITHOUT ROWID;

CREATE INDEX shards_by_phase ON shards (phase, window_ends_at);

CREATE TABLE leases (
    seq           INTEGER PRIMARY KEY AUTOINCREMENT,
    id            TEXT NOT NULL UNIQUE,
    job_id        TEXT NOT NULL,
    shard_index   INTEGER NOT NULL,
    worker_id     TEXT NOT NULL REFERENCES members (id),
    runtime       TEXT NOT NULL,
    quoted_ncu    REAL NOT NULL,
    granted_at    INTEGER NOT NULL,
    expires_at    INTEGER NOT NULL,
    -- 'submitted' means the receipt is in but the shard is not decided yet.
    state         TEXT NOT NULL CHECK (state IN
        ('active', 'submitted', 'paid', 'outvoted', 'unpaid', 'lapsed', 'released')),
    output_sha256 TEXT,
    receipt       TEXT,
    FOREIGN KEY (job_id, shard_index) REFERENCES shards (job_id, shard_index)
) STRICT;

CREATE UNIQUE INDEX one_active_lease_per_shard
    ON leases (job_id, shard_index) WHERE state = 'active';
CREATE INDEX leases_by_shard ON leases (job_id, shard_index, state);
CREATE INDEX leases_by_state ON leases (state, expires_at);
CREATE INDEX leases_by_worker ON leases (worker_id, state);

CREATE TABLE escrows (
    job_id           TEXT PRIMARY KEY REFERENCES jobs (id),
    requester_id     TEXT NOT NULL REFERENCES members (id),
    locked_ncu       REAL NOT NULL,
    decaying_ncu     REAL NOT NULL,
    locked_at        INTEGER NOT NULL,
    publish_target   TEXT NOT NULL,
    license          TEXT NOT NULL,
    window_hours     INTEGER NOT NULL,
    deadline         INTEGER,
    status           TEXT NOT NULL
        CHECK (status IN ('locked', 'settled', 'forfeited', 'released')),
    published_digest TEXT,
    -- Publication reported by the requester, awaiting confirmation.
    claim_revision   TEXT,
    claim_sha256     TEXT,
    claimed_at       INTEGER
) STRICT;
