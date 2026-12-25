-- What members could run when they asked for work. A peer gets no work that nobody here
-- could check (RFC-0008 §4.1).
CREATE TABLE offers (
    runtime   TEXT NOT NULL,
    primitive TEXT NOT NULL,
    member_id TEXT NOT NULL REFERENCES members (id),
    -- The most that they offered within a day, on a single machine.
    vram_gb   INTEGER NOT NULL,
    asked_at  INTEGER NOT NULL,
    PRIMARY KEY (runtime, primitive, member_id)
) STRICT, WITHOUT ROWID;
