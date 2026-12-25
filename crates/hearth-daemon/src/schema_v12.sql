-- A score of a peer that no longer helps to decide, because it would blame somebody or
-- make the shard fail (RFC-0008 §5.1).
ALTER TABLE leases ADD COLUMN set_aside INTEGER NOT NULL DEFAULT 0;
-- A text of a peer that did not count, because members contradicted it or each other. The
-- peer does not get this shard again (RFC-0008 §4.1).
ALTER TABLE leases ADD COLUMN contradicted INTEGER NOT NULL DEFAULT 0;

-- What this Guild owes its peers, with one entry for each of their results (RFC-0008 §6.1).
-- Nothing here ever changes, because the peer may have a signed copy.
CREATE TABLE account_entries (
    peer      TEXT NOT NULL,
    number    INTEGER NOT NULL,
    lease_id  TEXT NOT NULL UNIQUE,
    -- As JSON.
    entry     TEXT NOT NULL,
    -- These two stand for all entries up to this one.
    total_ncu REAL NOT NULL,
    digest    TEXT NOT NULL,
    PRIMARY KEY (peer, number)
) STRICT, WITHOUT ROWID;
