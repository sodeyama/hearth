-- Verdicts that a member lost and no operator has looked at yet (RFC-0002 §5.3). They
-- replace the reliability, which also rose with results that nobody had checked.
ALTER TABLE members ADD COLUMN open_cases INTEGER NOT NULL DEFAULT 0;
-- A loss cost 0.25, and whoever fell below 0.4 got no more leases.
UPDATE members
SET open_cases = CASE
    WHEN reliability < 0.4 THEN 3
    WHEN reliability < 0.745 THEN 2
    WHEN reliability < 0.995 THEN 1
    ELSE 0
END;
ALTER TABLE members DROP COLUMN reliability;

-- What the requester sets aside until the shard is decided: the quote and the price of
-- an audit for a first execution, nothing for those who look at it (RFC-0002 §3).
ALTER TABLE leases ADD COLUMN reserved_ncu REAL NOT NULL DEFAULT 0;
UPDATE leases SET reserved_ncu = quoted_ncu;

-- Results count in this order (RFC-0002 §5.3). A clock can go back, this cannot.
ALTER TABLE leases ADD COLUMN handed_in INTEGER NOT NULL DEFAULT 0;
CREATE INDEX leases_by_handing_in ON leases (handed_in);
