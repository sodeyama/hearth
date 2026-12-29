CREATE TABLE scoped_downloads (
    job TEXT NOT NULL REFERENCES scoped_jobs(job),
    request TEXT NOT NULL CHECK(length(request)=32),
    authorization BLOB NOT NULL CHECK(length(authorization) BETWEEN 1 AND 16384),
    reference TEXT NOT NULL CHECK(length(reference)=64),
    receipt BLOB NOT NULL CHECK(length(receipt) BETWEEN 1 AND 16384),
    retrieved_ms INTEGER NOT NULL CHECK(retrieved_ms>0),
    PRIMARY KEY (job,request)
) STRICT;
CREATE INDEX scoped_download_receipt ON scoped_downloads(job,reference);
