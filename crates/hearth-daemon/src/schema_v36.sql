CREATE TABLE scoped_jobs (
    job TEXT PRIMARY KEY CHECK(length(job) = 32),
    owner TEXT NOT NULL REFERENCES members(id),
    member_key TEXT NOT NULL,
    broker_key TEXT NOT NULL,
    manifest TEXT NOT NULL CHECK(length(CAST(manifest AS BLOB)) BETWEEN 1 AND 65536),
    approval BLOB NOT NULL CHECK(length(approval) BETWEEN 1 AND 16384),
    stage BLOB NOT NULL CHECK(length(stage) BETWEEN 1 AND 16384),
    request TEXT NOT NULL CHECK(length(request) = 32),
    recorded_ms INTEGER NOT NULL CHECK(recorded_ms > 0),
    withdrawn BLOB CHECK(withdrawn IS NULL OR length(withdrawn) BETWEEN 1 AND 16384),
    closed_ms INTEGER CHECK(closed_ms IS NULL OR closed_ms >= recorded_ms),
    CHECK((withdrawn IS NULL) = (closed_ms IS NULL)),
    UNIQUE(owner,request)
) STRICT;

CREATE INDEX scoped_by_owner ON scoped_jobs(owner,member_key,broker_key,job);

CREATE TABLE scoped_writers (
    job TEXT NOT NULL REFERENCES scoped_jobs(job),
    domain TEXT NOT NULL,
    broker_key TEXT NOT NULL,
    member TEXT NOT NULL,
    member_key TEXT NOT NULL,
    PRIMARY KEY(job,member),
    UNIQUE(job,member_key)
) STRICT;

CREATE INDEX scoped_by_writer ON scoped_writers(domain,broker_key,member,member_key,job);
