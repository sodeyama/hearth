-- The worker knows only the lease ID. Keep it unique across both directions
-- and all peers, including after a return or a restart.
CREATE TABLE relays (
    lease_id         TEXT PRIMARY KEY,
    peer             TEXT NOT NULL,
    lease            TEXT NOT NULL,
    answers          TEXT NOT NULL,
    hard_end         INTEGER NOT NULL,
    max_output_bytes INTEGER NOT NULL,
    output_sha256    TEXT,
    FOREIGN KEY (peer, lease_id) REFERENCES borrowed_leases (peer, lease_id)
) STRICT, WITHOUT ROWID;

CREATE INDEX active_borrower ON borrowed_leases (member_id)
    WHERE state = 'held';
CREATE INDEX relay_output ON relays (output_sha256) WHERE output_sha256 IS NOT NULL;

CREATE TRIGGER local_id BEFORE INSERT ON leases
WHEN EXISTS (SELECT 1 FROM relays WHERE lease_id = NEW.id)
BEGIN
    SELECT RAISE(ABORT, 'lease ID already in use');
END;

-- Retain the exact signed bytes once per job, even after the peer stops serving it.
CREATE TABLE relay_jobs (
    job_id TEXT PRIMARY KEY,
    signed TEXT NOT NULL
) STRICT, WITHOUT ROWID;

-- A copy waits for the first poll. A member can have one visit in flight.
CREATE TABLE peer_polls (
    member_id TEXT PRIMARY KEY REFERENCES members(id),
    sha256    TEXT NOT NULL UNIQUE REFERENCES requests(sha256) ON DELETE CASCADE,
    until_ms  INTEGER NOT NULL
) STRICT, WITHOUT ROWID;
