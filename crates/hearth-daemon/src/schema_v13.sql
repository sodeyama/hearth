-- How far this Guild relies on its peers (RFC-0008 §5.2). A peer without a row has not
-- earned anything yet.
CREATE TABLE peers (
    domain     TEXT PRIMARY KEY,
    -- Price of its texts that passed an audit since an operator last closed a case.
    passed_ncu REAL NOT NULL
) STRICT, WITHOUT ROWID;

-- Workers of peers who lost a verdict, until an operator has looked at it.
CREATE TABLE peer_cases (
    domain    TEXT NOT NULL,
    -- GitHub does not tell upper from lower case.
    handle    TEXT NOT NULL COLLATE NOCASE,
    opened_at INTEGER NOT NULL,
    PRIMARY KEY (domain, handle)
) STRICT, WITHOUT ROWID;

-- Verified without an audit, from a worker who lost a verdict on something else.
ALTER TABLE shards ADD COLUMN doubtful INTEGER NOT NULL DEFAULT 0;

-- To find members who had a shard for another Guild before.
CREATE INDEX members_by_handle ON members (handle COLLATE NOCASE);
