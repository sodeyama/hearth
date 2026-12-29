CREATE TABLE managed_receipts (
    slot TEXT PRIMARY KEY REFERENCES managed_slots(slot),
    lease TEXT NOT NULL UNIQUE REFERENCES managed_attempts(lease),
    delivery TEXT NOT NULL UNIQUE,
    accepted_ms INTEGER NOT NULL CHECK(accepted_ms > 0),
    proof BLOB NOT NULL CHECK(length(proof) BETWEEN 1 AND 131072),
    receipt BLOB NOT NULL CHECK(length(receipt) BETWEEN 1 AND 16384),
    output BLOB NOT NULL CHECK(length(output) BETWEEN 1 AND 67108864),
    metrics BLOB NOT NULL CHECK(length(metrics) BETWEEN 1 AND 16384),
    draw BLOB NOT NULL,
    audit TEXT NOT NULL DEFAULT 'waiting' CHECK(audit='waiting')
) STRICT;
