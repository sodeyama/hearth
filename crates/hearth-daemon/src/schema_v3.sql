-- Which file a requester reported, and how checking it goes (RFC-0005).
ALTER TABLE escrows ADD COLUMN claim_path TEXT;
-- Why the last check did not confirm the report.
ALTER TABLE escrows ADD COLUMN claim_problem TEXT;
-- Null if only an operator can decide, as for reports from before this version.
ALTER TABLE escrows ADD COLUMN next_check_at INTEGER;
