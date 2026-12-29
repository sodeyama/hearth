CREATE TABLE managed_starts (
    lease TEXT PRIMARY KEY REFERENCES managed_attempts(lease),
    started_ms INTEGER NOT NULL CHECK(started_ms>0),
    recorded_ms INTEGER NOT NULL CHECK(recorded_ms>=started_ms),
    events BLOB NOT NULL CHECK(length(events) BETWEEN 1 AND 65536)
) STRICT;
