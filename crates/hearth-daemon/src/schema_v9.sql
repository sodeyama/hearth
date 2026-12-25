-- Members of a peer can have leases, too (RFC-0008 §4.1). SQLite cannot drop the
-- reference to `members`, so this copies the table.
CREATE TABLE new_leases (
    seq           INTEGER PRIMARY KEY AUTOINCREMENT,
    id            TEXT NOT NULL UNIQUE,
    job_id        TEXT NOT NULL,
    shard_index   INTEGER NOT NULL,
    worker_id     TEXT NOT NULL,
    -- Whom the lease counts for: the worker, or the domain of their Guild if it is a
    -- peer. All members of a peer count as one.
    holder        TEXT NOT NULL,
    -- The key of a worker from a peer. That of a member is in `members`.
    worker_key    TEXT,
    runtime       TEXT NOT NULL,
    quoted_ncu    REAL NOT NULL,
    -- What the requester sets aside until the shard is decided: the quote and the price of
    -- an audit for a first execution, nothing for those who look at it (RFC-0002 §3).
    reserved_ncu  REAL NOT NULL,
    granted_at    INTEGER NOT NULL,
    expires_at    INTEGER NOT NULL,
    -- 'submitted' means the receipt is in but the shard is not decided yet.
    state         TEXT NOT NULL CHECK (state IN
        ('active', 'submitted', 'paid', 'outvoted', 'unpaid', 'lapsed', 'released')),
    -- Whether the lease is for scoring the output of the primary (RFC-0006).
    scoring       INTEGER NOT NULL,
    output_sha256 TEXT,
    receipt       TEXT,
    -- Results count in this order (RFC-0002 §5.3). A clock can go back, this cannot.
    handed_in     INTEGER NOT NULL DEFAULT 0,
    FOREIGN KEY (job_id, shard_index) REFERENCES shards (job_id, shard_index),
    CHECK ((holder = worker_id) = (worker_key IS NULL))
) STRICT;

INSERT INTO new_leases (seq, id, job_id, shard_index, worker_id, holder, runtime, quoted_ncu,
                        reserved_ncu, granted_at, expires_at, state, scoring, output_sha256,
                        receipt, handed_in)
SELECT seq, id, job_id, shard_index, worker_id, worker_id, runtime, quoted_ncu,
       reserved_ncu, granted_at, expires_at, state, scoring, output_sha256,
       receipt, handed_in
FROM leases;

DROP TABLE leases;
ALTER TABLE new_leases RENAME TO leases;

CREATE UNIQUE INDEX one_active_lease_per_shard
    ON leases (job_id, shard_index) WHERE state = 'active';
CREATE INDEX leases_by_shard ON leases (job_id, shard_index, state);
CREATE INDEX leases_by_state ON leases (state, expires_at);
CREATE INDEX leases_by_holder ON leases (holder, state, expires_at);
CREATE INDEX leases_of_members ON leases (seq) WHERE worker_key IS NULL;
CREATE INDEX leases_by_handing_in ON leases (handed_in);
