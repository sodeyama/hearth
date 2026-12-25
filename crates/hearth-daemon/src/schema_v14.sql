-- To find outputs that no receipt names, and whether anybody else has the same one
-- (RFC-0002 §4).
CREATE INDEX leases_by_output ON leases (output_sha256) WHERE output_sha256 IS NOT NULL;
CREATE INDEX leases_with_unused_outputs ON leases (seq)
    WHERE state IN ('lapsed', 'released') AND NOT scoring AND output_sha256 IS NOT NULL;
