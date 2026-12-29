CREATE TABLE scoped_escrows (
    job TEXT PRIMARY KEY REFERENCES scoped_jobs(job),
    terms BLOB NOT NULL CHECK(length(terms) BETWEEN 1 AND 16384),
    pinned_ms INTEGER NOT NULL CHECK(pinned_ms>0)
) STRICT;
CREATE TABLE scoped_reports (
    job TEXT PRIMARY KEY REFERENCES scoped_escrows(job),
    report BLOB NOT NULL CHECK(length(report) BETWEEN 1 AND 16384),
    reported_ms INTEGER NOT NULL CHECK(reported_ms>0)
) STRICT;
CREATE TABLE scoped_observations (
    job TEXT NOT NULL REFERENCES scoped_reports(job),
    position INTEGER NOT NULL CHECK(position>0),
    reference TEXT NOT NULL UNIQUE CHECK(length(reference)=64),
    proof BLOB NOT NULL CHECK(length(proof) BETWEEN 1 AND 16384),
    checked_ms INTEGER NOT NULL CHECK(checked_ms>0),
    next_ms INTEGER CHECK(next_ms IS NULL OR next_ms>checked_ms),
    settled BLOB CHECK(settled IS NULL OR length(settled) BETWEEN 1 AND 16384),
    CHECK((next_ms IS NULL)<>(settled IS NULL)),
    PRIMARY KEY(job,position)
) STRICT;
CREATE UNIQUE INDEX scoped_decided_once ON scoped_observations(job) WHERE settled IS NOT NULL;
