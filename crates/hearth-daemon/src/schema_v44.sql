CREATE TABLE scoped_waits (
    execution TEXT NOT NULL REFERENCES managed_bindings(execution),
    poll TEXT NOT NULL CHECK(length(poll)=32),
    reference TEXT NOT NULL UNIQUE CHECK(length(reference)=64),
    offer TEXT NOT NULL UNIQUE CHECK(length(offer)=64),
    reservation TEXT NOT NULL UNIQUE REFERENCES managed_fences(reservation),
    issued_ms INTEGER NOT NULL CHECK(issued_ms>0),
    provision BLOB NOT NULL CHECK(length(provision) BETWEEN 1 AND 16384),
    answer BLOB NOT NULL CHECK(length(answer) BETWEEN 1 AND 16384),
    PRIMARY KEY(execution,poll)
) STRICT;

CREATE INDEX scoped_wait_history ON scoped_waits(execution,issued_ms);
