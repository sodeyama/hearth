CREATE TABLE trial_polls (
    execution TEXT NOT NULL,
    request TEXT NOT NULL,
    admission TEXT NOT NULL REFERENCES trial_admissions(digest),
    intent TEXT NOT NULL CHECK(length(intent)=32),
    dispatch TEXT NOT NULL UNIQUE CHECK(length(dispatch)=64),
    claim BLOB NOT NULL CHECK(length(claim) BETWEEN 1 AND 16384),
    confirmation BLOB NOT NULL CHECK(length(confirmation) BETWEEN 1 AND 16384),
    PRIMARY KEY(execution,request),
    UNIQUE(execution,intent),
    FOREIGN KEY(execution,request) REFERENCES managed_polls(execution,request)
) STRICT;
CREATE INDEX trial_dispatch_by_admission ON trial_polls(admission);
