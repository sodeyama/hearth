-- Follow every job for which we relayed a delivery. A notice of a later
-- payment can still contradict the list after we confirmed a publication.
CREATE TABLE peer_publications (
    peer         TEXT NOT NULL,
    job_id       TEXT NOT NULL REFERENCES relay_jobs(job_id),
    first_at     INTEGER NOT NULL,
    next_check   INTEGER NOT NULL,
    deadline     INTEGER,
    claim        TEXT,
    reported_at  INTEGER,
    state        TEXT NOT NULL DEFAULT 'pending'
                 CHECK (state IN ('pending', 'confirmed', 'case', 'dismissed')),
    problem      TEXT,
    version      INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (peer, job_id),
    CHECK ((reported_at IS NULL) = (claim IS NULL))
) STRICT, WITHOUT ROWID;

CREATE INDEX publication_due ON peer_publications (peer, next_check) WHERE state = 'pending';
CREATE INDEX publication_cases ON peer_publications (peer) WHERE state = 'case';

-- Keep the first list, including gaps left by failed shards. A deadline
-- means the list arrived, even if it was empty.
CREATE TABLE peer_parts (
    peer        TEXT NOT NULL,
    job_id      TEXT NOT NULL,
    shard_index INTEGER NOT NULL,
    sha256      TEXT NOT NULL,
    size        INTEGER NOT NULL,
    PRIMARY KEY (peer, job_id, shard_index),
    FOREIGN KEY (peer, job_id) REFERENCES peer_publications (peer, job_id)
) STRICT, WITHOUT ROWID;

INSERT INTO peer_publications (peer, job_id, first_at, next_check)
SELECT peer, job_id, MIN(delivered_at), MIN(delivered_at)
FROM borrowed_leases JOIN relays USING (peer, lease_id)
WHERE delivered_at IS NOT NULL GROUP BY peer, job_id;

CREATE TRIGGER watch_publication AFTER UPDATE OF delivered_at ON borrowed_leases
WHEN NEW.delivered_at IS NOT NULL AND EXISTS (
    SELECT 1 FROM relays WHERE lease_id = NEW.lease_id AND peer = NEW.peer
)
BEGIN
    INSERT INTO peer_publications (peer, job_id, first_at, next_check)
    VALUES (NEW.peer, NEW.job_id, NEW.delivered_at, NEW.delivered_at)
    ON CONFLICT DO NOTHING;
END;

CREATE INDEX paid_by_job ON borrowed_leases (peer, job_id) WHERE state = 'paid';

-- The same comparison serves both orders of arrival. A paid score
-- concerns somebody else's text, which need not have been accepted.
CREATE VIEW missing_peer_text AS
SELECT b.peer, b.job_id, b.lease_id, b.shard_index
FROM borrowed_leases b JOIN relays r USING (peer, lease_id)
WHERE b.state = 'paid' AND json_extract(r.lease, '$.output_to_score') IS NULL
AND NOT EXISTS (
    SELECT 1 FROM peer_parts p
    WHERE p.peer = b.peer AND p.job_id = b.job_id AND p.shard_index = b.shard_index
      AND p.sha256 = r.output_sha256
);

CREATE TRIGGER check_late_payment AFTER UPDATE OF state ON borrowed_leases
WHEN OLD.state <> 'paid' AND NEW.state = 'paid'
BEGIN
    -- Even after dismissal this payment is new information. Invalidate
    -- any decision still on the way about the previous facts.
    UPDATE peer_publications SET state = 'case', version = version + 1,
        problem = 'a paid text is missing from the list at shard ' || NEW.shard_index
    WHERE peer = NEW.peer AND job_id = NEW.job_id
      AND (deadline IS NOT NULL OR state IN ('case', 'dismissed'))
      AND EXISTS (SELECT 1 FROM missing_peer_text
                  WHERE peer = NEW.peer AND lease_id = NEW.lease_id);
END;
