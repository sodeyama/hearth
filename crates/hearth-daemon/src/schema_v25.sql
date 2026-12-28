CREATE TABLE owner_devices (
    id TEXT NOT NULL,
    generation INTEGER NOT NULL CHECK(generation BETWEEN 1 AND 4294967295),
    owner TEXT NOT NULL REFERENCES members(id),
    device_key TEXT NOT NULL UNIQUE,
    fingerprint TEXT NOT NULL UNIQUE,
    request_id TEXT NOT NULL UNIQUE,
    proof TEXT NOT NULL,
    registered_s INTEGER NOT NULL,
    revoked_s INTEGER,
    last_seen_s INTEGER,
    report_sequence INTEGER NOT NULL DEFAULT 0,
    stop_revision INTEGER NOT NULL DEFAULT 0,
    closed_through INTEGER NOT NULL DEFAULT 0 CHECK(closed_through BETWEEN 0 AND stop_revision),
    PRIMARY KEY (id, generation),
    UNIQUE (owner, id, generation)
) STRICT;

CREATE UNIQUE INDEX current_device ON owner_devices(id) WHERE revoked_s IS NULL;
CREATE INDEX inventory ON owner_devices(owner, id, generation DESC);

CREATE TABLE owner_stops (
    owner TEXT NOT NULL REFERENCES members(id),
    request_id TEXT NOT NULL,
    scope TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK(revision BETWEEN 1 AND 4294967295),
    requested_s INTEGER NOT NULL,
    PRIMARY KEY (owner, request_id),
    UNIQUE (owner, revision)
) STRICT;

CREATE TABLE stop_targets (
    owner TEXT NOT NULL,
    request_id TEXT NOT NULL,
    device_id TEXT NOT NULL,
    generation INTEGER NOT NULL,
    PRIMARY KEY (owner, request_id, device_id),
    FOREIGN KEY (owner, request_id) REFERENCES owner_stops(owner, request_id),
    FOREIGN KEY (owner, device_id, generation) REFERENCES owner_devices(owner, id, generation)
) STRICT;
