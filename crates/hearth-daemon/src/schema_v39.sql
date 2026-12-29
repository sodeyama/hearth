CREATE TABLE scoped_witnesses (
    rehearsal TEXT PRIMARY KEY CHECK(length(rehearsal)=64),
    bid TEXT NOT NULL UNIQUE REFERENCES scoped_preparations(bid),
    approval BLOB NOT NULL CHECK(length(approval) BETWEEN 1 AND 16384),
    testimony BLOB NOT NULL CHECK(length(testimony) BETWEEN 1 AND 16384),
    prior_window BLOB NOT NULL CHECK(length(prior_window) BETWEEN 1 AND 16384),
    private_proof BLOB NOT NULL CHECK(length(private_proof) BETWEEN 1 AND 131072),
    recorded_ms INTEGER NOT NULL CHECK(recorded_ms>0)
) STRICT;

CREATE TABLE scoped_samples (
    rehearsal TEXT PRIMARY KEY CHECK(length(rehearsal)=64),
    choice TEXT NOT NULL UNIQUE REFERENCES scoped_commitments(choice),
    approval BLOB NOT NULL CHECK(length(approval) BETWEEN 1 AND 16384),
    testimony BLOB NOT NULL CHECK(length(testimony) BETWEEN 1 AND 16384),
    output BLOB NOT NULL CHECK(length(output) BETWEEN 1 AND 67108864),
    metrics BLOB NOT NULL CHECK(length(metrics) BETWEEN 1 AND 16384),
    sample BLOB NOT NULL CHECK(length(sample) BETWEEN 1 AND 16384),
    received_ms INTEGER NOT NULL CHECK(received_ms>0)
) STRICT;

CREATE TABLE scoped_questions (
    rehearsal TEXT NOT NULL REFERENCES scoped_samples(rehearsal),
    position INTEGER NOT NULL CHECK(position BETWEEN 1 AND 3),
    voter TEXT NOT NULL REFERENCES members(id),
    slot TEXT NOT NULL UNIQUE CHECK(length(slot)=32),
    task BLOB NOT NULL CHECK(length(task) BETWEEN 1 AND 16384),
    question BLOB NOT NULL CHECK(length(question) BETWEEN 1 AND 16384),
    PRIMARY KEY(rehearsal,position),
    UNIQUE(rehearsal,voter),
    UNIQUE(rehearsal,position,voter,slot)
) STRICT;

CREATE TABLE scoped_opinions (
    rehearsal TEXT NOT NULL REFERENCES scoped_samples(rehearsal),
    position INTEGER NOT NULL CHECK(position BETWEEN 1 AND 3),
    voter TEXT NOT NULL REFERENCES members(id),
    slot TEXT NOT NULL UNIQUE CHECK(length(slot)=32),
    proof BLOB NOT NULL CHECK(length(proof) BETWEEN 1 AND 65536),
    received_ms INTEGER NOT NULL CHECK(received_ms>0),
    PRIMARY KEY(rehearsal,position),
    UNIQUE(rehearsal,voter),
    FOREIGN KEY(rehearsal,position,voter,slot) REFERENCES scoped_questions(rehearsal,position,voter,slot)
) STRICT;
