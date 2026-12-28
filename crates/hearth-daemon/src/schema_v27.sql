CREATE TABLE private_home (
    slot INTEGER PRIMARY KEY CHECK(slot=1),
    domain TEXT NOT NULL,
    broker_key TEXT NOT NULL
) STRICT;

CREATE INDEX reserved_execution_keys ON leases(worker_key)
    WHERE worker_key IS NOT NULL AND (state='active' OR receipt IS NOT NULL);

ALTER TABLE owner_devices ADD COLUMN report_digest TEXT;

CREATE TABLE stop_proofs (
    owner TEXT NOT NULL,
    request_id TEXT NOT NULL,
    signer TEXT NOT NULL,
    uri TEXT NOT NULL,
    signed_ms INTEGER NOT NULL,
    body BLOB NOT NULL,
    signature TEXT NOT NULL,
    PRIMARY KEY (owner, request_id),
    FOREIGN KEY (owner, request_id) REFERENCES owner_stops(owner, request_id)
) STRICT;
