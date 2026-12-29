CREATE TABLE scoped_preparations (
    bid TEXT PRIMARY KEY REFERENCES scoped_bids(reference),
    choice TEXT NOT NULL UNIQUE CHECK(length(choice)=64),
    selection BLOB NOT NULL CHECK(length(selection) BETWEEN 1 AND 16384),
    proof BLOB NOT NULL CHECK(length(proof) BETWEEN 1 AND 16384)
) STRICT;

CREATE TABLE scoped_commitments (
    choice TEXT PRIMARY KEY REFERENCES scoped_choices(reference),
    proof BLOB NOT NULL CHECK(length(proof) BETWEEN 1 AND 16384)
) STRICT;
