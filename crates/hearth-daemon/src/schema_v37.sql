CREATE TABLE scoped_clock (
    slot INTEGER PRIMARY KEY CHECK(slot=1),
    observed_ms INTEGER NOT NULL CHECK(observed_ms > 0)
) STRICT;

CREATE TABLE scoped_refusals (
    willingness TEXT NOT NULL CHECK(length(willingness)=64),
    signer TEXT NOT NULL,
    proof BLOB NOT NULL CHECK(length(proof) BETWEEN 1 AND 16384),
    recorded_ms INTEGER NOT NULL CHECK(recorded_ms > 0),
    PRIMARY KEY(willingness, signer)
) STRICT;

CREATE TABLE scoped_bids (
    reference TEXT PRIMARY KEY CHECK(length(reference)=64),
    writer TEXT NOT NULL REFERENCES members(id),
    route TEXT NOT NULL CHECK(length(route)=64),
    execution TEXT NOT NULL REFERENCES managed_bindings(execution),
    pool TEXT NOT NULL REFERENCES managed_pools(pool),
    offer TEXT NOT NULL UNIQUE CHECK(length(offer)=64),
    reservation TEXT NOT NULL UNIQUE REFERENCES managed_fences(reservation),
    poll TEXT NOT NULL CHECK(length(poll)=32),
    binding BLOB NOT NULL CHECK(length(binding) BETWEEN 1 AND 16384),
    provision BLOB NOT NULL CHECK(length(provision) BETWEEN 1 AND 16384),
    bid BLOB NOT NULL CHECK(length(bid) BETWEEN 1 AND 16384),
    issued_ms INTEGER NOT NULL CHECK(issued_ms > 0),
    returned_ms INTEGER CHECK(returned_ms IS NULL OR returned_ms >= issued_ms),
    release BLOB CHECK(release IS NULL OR length(release) BETWEEN 1 AND 16384),
    proofs BLOB CHECK(proofs IS NULL OR length(proofs) BETWEEN 1 AND 16384),
    CHECK((returned_ms IS NULL) = (release IS NULL)),
    CHECK((returned_ms IS NULL) = (proofs IS NULL)),
    UNIQUE(execution,poll)
) STRICT;

CREATE UNIQUE INDEX scoped_busy_pool ON scoped_bids(pool) WHERE returned_ms IS NULL;
CREATE UNIQUE INDEX scoped_busy_device ON scoped_bids(execution) WHERE returned_ms IS NULL;
CREATE INDEX scoped_busy_member ON scoped_bids(writer) WHERE returned_ms IS NULL;

CREATE TABLE scoped_choices (
    reference TEXT PRIMARY KEY CHECK(length(reference)=64),
    job TEXT NOT NULL REFERENCES scoped_jobs(job),
    shard INTEGER NOT NULL CHECK(shard BETWEEN 0 AND 4294967295),
    attempt INTEGER NOT NULL CHECK(attempt BETWEEN 1 AND 4294967295),
    lease TEXT NOT NULL UNIQUE CHECK(length(lease)=32),
    writer TEXT NOT NULL,
    route BLOB NOT NULL CHECK(length(route) BETWEEN 1 AND 16384),
    bid_reference TEXT NOT NULL UNIQUE CHECK(length(bid_reference)=64),
    bid BLOB NOT NULL CHECK(length(bid) BETWEEN 1 AND 16384),
    choice BLOB NOT NULL CHECK(length(choice) BETWEEN 1 AND 16384),
    issued_ms INTEGER NOT NULL CHECK(issued_ms > 0),
    returned_ms INTEGER CHECK(returned_ms IS NULL OR returned_ms >= issued_ms),
    release BLOB CHECK(release IS NULL OR length(release) BETWEEN 1 AND 16384),
    CHECK((returned_ms IS NULL) = (release IS NULL)),
    FOREIGN KEY(job,writer) REFERENCES scoped_writers(job,member),
    UNIQUE(job,shard,attempt)
) STRICT;

CREATE UNIQUE INDEX scoped_busy_shard ON scoped_choices(job,shard) WHERE returned_ms IS NULL;
CREATE INDEX scoped_member_choices ON scoped_choices(job,writer,shard,attempt);
