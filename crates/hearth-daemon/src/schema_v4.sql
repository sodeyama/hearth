-- Whether the lease is for scoring the output of the primary (RFC-0006).
ALTER TABLE leases ADD COLUMN scoring INTEGER NOT NULL DEFAULT 0;
