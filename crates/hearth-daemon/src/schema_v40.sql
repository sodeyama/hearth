CREATE TABLE scoped_journal (
    side TEXT NOT NULL CHECK(side IN ('home','provider')),
    home_key TEXT NOT NULL,
    provider_key TEXT NOT NULL CHECK(provider_key<>home_key),
    position INTEGER NOT NULL CHECK(position>0),
    reference TEXT NOT NULL CHECK(length(reference)=64),
    previous TEXT NOT NULL CHECK(length(previous)=64),
    rehearsal TEXT NOT NULL CHECK(length(rehearsal)=64),
    job TEXT NOT NULL CHECK(length(job)=32),
    shard INTEGER NOT NULL CHECK(shard BETWEEN 0 AND 4294967295),
    verified INTEGER NOT NULL CHECK(verified IN (0,1)),
    posting BLOB NOT NULL CHECK(length(posting) BETWEEN 1 AND 16384),
    ack BLOB CHECK(ack IS NULL OR length(ack) BETWEEN 1 AND 16384),
    PRIMARY KEY(side,home_key,provider_key,position),
    UNIQUE(side,reference),
    UNIQUE(side,rehearsal),
    UNIQUE(side,home_key,provider_key,previous),
    CHECK(side='home' OR ack IS NOT NULL)
) STRICT;

CREATE UNIQUE INDEX scoped_verified_once ON scoped_journal(side,home_key,job,shard) WHERE verified=1;
CREATE INDEX scoped_job_history ON scoped_journal(side,home_key,job,shard);
