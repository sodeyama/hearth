CREATE TABLE managed_jobs (
    seq INTEGER PRIMARY KEY,
    job TEXT NOT NULL UNIQUE,
    owner TEXT NOT NULL REFERENCES members(id),
    manifest TEXT NOT NULL,
    signature TEXT NOT NULL,
    salt TEXT NOT NULL,
    registered_ms INTEGER NOT NULL,
    closed_ms INTEGER
) STRICT;

CREATE INDEX managed_queue ON managed_jobs(owner, seq) WHERE closed_ms IS NULL;

CREATE TABLE managed_orders (
    reference TEXT PRIMARY KEY,
    request TEXT NOT NULL UNIQUE,
    job TEXT NOT NULL REFERENCES managed_jobs(job),
    generation INTEGER NOT NULL CHECK(generation > 0),
    signed BLOB NOT NULL,
    expires_ms INTEGER NOT NULL,
    recorded_ms INTEGER NOT NULL,
    retired_ms INTEGER CHECK(retired_ms >= recorded_ms),
    UNIQUE(job, generation)
) STRICT;

CREATE UNIQUE INDEX managed_current_order ON managed_orders(job) WHERE retired_ms IS NULL;

CREATE TABLE managed_candidates (
    approval TEXT NOT NULL REFERENCES managed_orders(reference),
    ordinal INTEGER NOT NULL CHECK(ordinal BETWEEN 0 AND 31),
    offer TEXT NOT NULL REFERENCES managed_permissions(offer),
    PRIMARY KEY(approval, ordinal),
    UNIQUE(approval, offer)
) STRICT;
CREATE INDEX managed_orders_by_offer ON managed_candidates(offer, approval);

CREATE TABLE managed_slots (
    slot TEXT PRIMARY KEY,
    job TEXT NOT NULL REFERENCES managed_jobs(job),
    shard INTEGER NOT NULL CHECK(shard >= 0),
    attempt INTEGER NOT NULL DEFAULT 0 CHECK(attempt BETWEEN 0 AND 4294967295),
    state TEXT NOT NULL DEFAULT 'open' CHECK(state IN ('open','held','accepted','closed')),
    UNIQUE(job, shard)
) STRICT;
CREATE INDEX managed_ready ON managed_slots(job, shard) WHERE state='open';

CREATE TABLE managed_fences (
    pool TEXT NOT NULL REFERENCES managed_pools(pool),
    epoch INTEGER NOT NULL CHECK(epoch > 0),
    reservation TEXT NOT NULL UNIQUE,
    PRIMARY KEY(pool, epoch)
) STRICT;

CREATE TABLE managed_attempts (
    lease TEXT PRIMARY KEY,
    slot TEXT NOT NULL REFERENCES managed_slots(slot),
    attempt INTEGER NOT NULL CHECK(attempt BETWEEN 1 AND 4294967295),
    owner TEXT NOT NULL REFERENCES members(id),
    approval TEXT NOT NULL REFERENCES managed_orders(reference),
    execution TEXT NOT NULL REFERENCES managed_bindings(execution),
    pool TEXT NOT NULL REFERENCES managed_pools(pool),
    reservation TEXT NOT NULL UNIQUE REFERENCES managed_fences(reservation),
    reference TEXT NOT NULL UNIQUE,
    assignment BLOB NOT NULL,
    expires_ms INTEGER NOT NULL,
    state TEXT NOT NULL CHECK(state IN ('held','accepted','surrendered','expired')),
    returned_ms INTEGER,
    release BLOB,
    CHECK((returned_ms IS NULL) = (release IS NULL)),
    CHECK(state='accepted' OR (state='held') = (returned_ms IS NULL)),
    UNIQUE(slot, attempt)
) STRICT;
CREATE UNIQUE INDEX managed_one_attempt ON managed_attempts(slot) WHERE returned_ms IS NULL;
CREATE UNIQUE INDEX managed_one_acceptance ON managed_attempts(slot) WHERE state='accepted';
CREATE UNIQUE INDEX managed_one_pool ON managed_attempts(pool) WHERE returned_ms IS NULL;
CREATE INDEX managed_active_member ON managed_attempts(owner) WHERE returned_ms IS NULL;
CREATE INDEX managed_active_order ON managed_attempts(approval) WHERE returned_ms IS NULL;

CREATE TABLE managed_polls (
    execution TEXT NOT NULL REFERENCES managed_bindings(execution),
    request TEXT NOT NULL,
    reference TEXT NOT NULL UNIQUE,
    evidence BLOB NOT NULL,
    disposition BLOB NOT NULL,
    lease TEXT UNIQUE REFERENCES managed_attempts(lease),
    PRIMARY KEY(execution, request)
) STRICT;
