-- What the verifier of a job expects for each dataset item (RFC-0004 §3).
CREATE TABLE answers (
    job_id TEXT NOT NULL REFERENCES jobs (id),
    item   INTEGER NOT NULL,
    answer REAL NOT NULL,
    PRIMARY KEY (job_id, item)
) STRICT, WITHOUT ROWID;
