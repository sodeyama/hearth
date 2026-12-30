CREATE INDEX managed_lease_history ON leases(worker_key) WHERE worker_key IS NOT NULL;

CREATE TABLE managed_pools (
    pool TEXT PRIMARY KEY CHECK(length(pool) = 64),
    enforcer TEXT NOT NULL UNIQUE
) STRICT;

CREATE TABLE managed_bindings (
    device TEXT NOT NULL,
    generation INTEGER NOT NULL,
    owner TEXT NOT NULL,
    execution TEXT NOT NULL UNIQUE,
    pool TEXT NOT NULL REFERENCES managed_pools(pool),
    instance TEXT NOT NULL UNIQUE,
    binding TEXT NOT NULL UNIQUE,
    request TEXT NOT NULL UNIQUE,
    enrolled_ms INTEGER NOT NULL CHECK(enrolled_ms > 0),
    evidence BLOB NOT NULL CHECK(length(evidence) BETWEEN 1 AND 65536),
    PRIMARY KEY(device, generation),
    FOREIGN KEY(owner, device, generation) REFERENCES owner_devices(owner, id, generation)
) STRICT;

CREATE TABLE managed_permissions (
    device TEXT NOT NULL,
    generation INTEGER NOT NULL,
    revision INTEGER NOT NULL CHECK(revision BETWEEN 1 AND 4294967295),
    offer TEXT NOT NULL UNIQUE,
    request TEXT NOT NULL UNIQUE,
    recorded_ms INTEGER NOT NULL CHECK(recorded_ms > 0),
    consent BLOB NOT NULL CHECK(length(consent) BETWEEN 1 AND 65536),
    withdrawn_ms INTEGER,
    PRIMARY KEY(device, generation, revision),
    FOREIGN KEY(device, generation) REFERENCES managed_bindings(device, generation)
) STRICT;
CREATE UNIQUE INDEX one_live_permission ON managed_permissions(device, generation)
    WHERE withdrawn_ms IS NULL;
CREATE INDEX managed_devices_by_owner ON managed_bindings(owner, device);
