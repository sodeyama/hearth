-- A returned lease no longer needs its copy. The broker deletes it outside
-- the transaction that ended the lease, just as for work at home.
ALTER TABLE relays ADD COLUMN unused INTEGER NOT NULL DEFAULT 0;
CREATE INDEX unused_copies ON relays (lease_id) WHERE unused AND output_sha256 IS NOT NULL;

CREATE TRIGGER forget_copy AFTER UPDATE OF state ON borrowed_leases
WHEN NEW.state = 'returned'
BEGIN
    UPDATE relays SET unused = 1 WHERE peer = NEW.peer AND lease_id = NEW.lease_id;
END;

UPDATE relays SET unused = 1 WHERE EXISTS (
    SELECT 1 FROM borrowed_leases b
    WHERE b.peer = relays.peer AND b.lease_id = relays.lease_id AND b.state = 'returned'
);
