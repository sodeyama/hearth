-- The working Guild keeps the latest signature and every entry that it covers.
-- The account is JSON with an empty entries array. Keep the key across rotations.
CREATE TABLE received_accounts (
    peer       TEXT PRIMARY KEY,
    public_key TEXT NOT NULL,
    account    TEXT NOT NULL
) STRICT, WITHOUT ROWID;

-- Different peers can choose the same lease ID. One peer cannot decide it twice.
CREATE TABLE received_entries (
    peer     TEXT NOT NULL,
    number   INTEGER NOT NULL,
    lease_id TEXT NOT NULL,
    entry    TEXT NOT NULL,
    PRIMARY KEY (peer, number),
    UNIQUE (peer, lease_id)
) STRICT, WITHOUT ROWID;
