CREATE TABLE trial_admissions (
    member TEXT NOT NULL REFERENCES members(id),
    member_key TEXT NOT NULL,
    request TEXT NOT NULL CHECK(length(request)=32),
    version INTEGER NOT NULL CHECK(version=1),
    proposal TEXT NOT NULL CHECK(length(proposal)=32),
    order_id TEXT NOT NULL CHECK(length(order_id)=32),
    job TEXT NOT NULL CHECK(length(job)=32),
    digest TEXT NOT NULL UNIQUE CHECK(length(digest)=64),
    submitted BLOB NOT NULL CHECK(length(submitted) BETWEEN 1 AND 524288),
    confirmed_order TEXT UNIQUE REFERENCES managed_orders(reference),
    decided_ms INTEGER NOT NULL CHECK(decided_ms>0),
    receipt BLOB NOT NULL UNIQUE CHECK(length(receipt) BETWEEN 1 AND 16384),
    PRIMARY KEY(member,member_key,request)
) STRICT;

CREATE UNIQUE INDEX trial_first_admission ON trial_admissions(job)
    WHERE confirmed_order IS NOT NULL;
CREATE INDEX trial_job_history ON trial_admissions(job);
CREATE INDEX trial_reviews ON trial_admissions(member,member_key,proposal);
CREATE INDEX trial_orders ON trial_admissions(member,member_key,order_id);
