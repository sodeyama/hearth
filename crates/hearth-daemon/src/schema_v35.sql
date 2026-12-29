CREATE TABLE capacity_challenges (
    execution TEXT NOT NULL REFERENCES managed_bindings(execution),
    audience TEXT NOT NULL CHECK(length(audience) = 64),
    session TEXT NOT NULL CHECK(length(session) = 32),
    generation TEXT NOT NULL UNIQUE CHECK(length(generation) = 32),
    issued_ms INTEGER NOT NULL CHECK(issued_ms > 0),
    cutoff_ms INTEGER NOT NULL CHECK(cutoff_ms > 0),
    stop_revision INTEGER NOT NULL CHECK(stop_revision >= 0),
    PRIMARY KEY(execution, audience)
) STRICT;

CREATE TABLE capacity_heads (
    execution TEXT NOT NULL REFERENCES managed_bindings(execution),
    audience TEXT NOT NULL CHECK(length(audience) = 64),
    session TEXT NOT NULL CHECK(length(session) = 32),
    generation TEXT NOT NULL UNIQUE CHECK(length(generation) = 32),
    revision INTEGER NOT NULL CHECK(revision BETWEEN 1 AND 4294967295),
    sequence INTEGER NOT NULL CHECK(sequence BETWEEN 1 AND 4294967295),
    stop_revision INTEGER NOT NULL CHECK(stop_revision >= 0),
    observed_ms INTEGER NOT NULL CHECK(observed_ms > 0),
    expires_ms INTEGER NOT NULL CHECK(expires_ms > observed_ms AND expires_ms - observed_ms <= 45000),
    cutoff_ms INTEGER NOT NULL CHECK(cutoff_ms >= 0),
    reference TEXT NOT NULL CHECK(length(reference) = 64),
    notice BLOB CHECK(notice IS NULL OR length(notice) BETWEEN 1 AND 8192),
    PRIMARY KEY(execution, audience)
) STRICT;

CREATE INDEX capacity_by_viewer ON capacity_heads(audience,session,generation)
    WHERE notice IS NOT NULL;
CREATE INDEX capacity_by_expiry ON capacity_heads(expires_ms) WHERE notice IS NOT NULL;

CREATE TABLE capacity_polls (
    viewer TEXT PRIMARY KEY CHECK(length(viewer) = 64),
    begins_ms INTEGER NOT NULL CHECK(begins_ms > 0),
    polls INTEGER NOT NULL CHECK(polls BETWEEN 1 AND 120)
) STRICT;

CREATE TABLE capacity_queries (
    viewer TEXT NOT NULL CHECK(length(viewer) = 64),
    request TEXT NOT NULL CHECK(length(request) = 32),
    issued_ms INTEGER NOT NULL CHECK(issued_ms > 0),
    PRIMARY KEY(viewer, request)
) STRICT;
CREATE INDEX capacity_by_query_age ON capacity_queries(issued_ms);
