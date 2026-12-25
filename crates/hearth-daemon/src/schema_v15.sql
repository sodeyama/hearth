-- A running lease keeps its upload limit even if the operator changes the policy.
-- Older leases have no recorded limit.
ALTER TABLE leases ADD COLUMN max_output_bytes INTEGER;
