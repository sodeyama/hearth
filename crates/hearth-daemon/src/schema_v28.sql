CREATE TABLE introduction_clock (
    slot INTEGER PRIMARY KEY CHECK (slot = 1),
    observed INTEGER NOT NULL CHECK (observed > 0)
) STRICT;

CREATE TABLE member_decisions (
    id TEXT PRIMARY KEY,
    application BLOB NOT NULL,
    decision BLOB NOT NULL
) STRICT;
