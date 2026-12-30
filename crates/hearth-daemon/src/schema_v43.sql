CREATE TABLE managed_stop_sets (
    owner TEXT NOT NULL,
    request TEXT NOT NULL,
    stamp BLOB NOT NULL CHECK(length(stamp) BETWEEN 1 AND 16384),
    targets BLOB NOT NULL CHECK(length(targets) BETWEEN 1 AND 262144),
    PRIMARY KEY(owner,request),
    FOREIGN KEY(owner,request) REFERENCES owner_stops(owner,request_id)
) STRICT;

CREATE TABLE managed_stop_proofs (
    owner TEXT NOT NULL,
    request TEXT NOT NULL,
    device TEXT NOT NULL,
    generation INTEGER NOT NULL,
    position INTEGER NOT NULL CHECK(position BETWEEN 1 AND 4),
    report TEXT NOT NULL UNIQUE CHECK(length(report)=64),
    evidence BLOB NOT NULL CHECK(length(evidence) BETWEEN 1 AND 16384),
    recorded_ms INTEGER NOT NULL CHECK(recorded_ms>0),
    PRIMARY KEY(owner,request,device,position),
    FOREIGN KEY(owner,request) REFERENCES managed_stop_sets(owner,request),
    FOREIGN KEY(owner,request,device) REFERENCES stop_targets(owner,request_id,device_id),
    FOREIGN KEY(owner,device,generation) REFERENCES owner_devices(owner,id,generation)
) STRICT;

CREATE INDEX managed_attempt_by_execution ON managed_attempts(execution) WHERE returned_ms IS NULL;
CREATE INDEX scoped_history_by_execution ON scoped_bids(execution,issued_ms);
