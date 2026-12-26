-- Version 17 accepted the same ID from different peers. Keep those
-- records for settlement. All new leases need an unused ID at home.
CREATE INDEX borrowed_by_id ON borrowed_leases (lease_id);

DROP TRIGGER local_id;
CREATE TRIGGER local_id BEFORE INSERT ON leases
WHEN EXISTS (SELECT 1 FROM borrowed_leases WHERE lease_id = NEW.id)
BEGIN
    SELECT RAISE(ABORT, 'lease ID already in use');
END;
