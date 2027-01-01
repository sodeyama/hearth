CREATE TABLE managed_audit_windows (
    slot TEXT PRIMARY KEY REFERENCES managed_receipts(slot) DEFERRABLE INITIALLY DEFERRED,
    accepted_ms INTEGER NOT NULL CHECK(accepted_ms > 0),
    hours INTEGER NOT NULL CHECK(hours BETWEEN 0 AND 4294967295
        AND accepted_ms <= 9223372036854775807 - hours * 3600000),
    deadline_ms INTEGER AS (accepted_ms + hours * 3600000) STORED,
    expired INTEGER NOT NULL CHECK(expired IN (0, 1) AND (hours > 0 OR expired = 1))
) STRICT;

INSERT INTO managed_audit_windows(slot, accepted_ms, hours, expired)
    SELECT slot, accepted_ms, 24, 0 FROM managed_receipts;

CREATE INDEX managed_due_audits ON managed_audit_windows(deadline_ms) WHERE expired = 0;

CREATE TRIGGER managed_first_window BEFORE INSERT ON managed_audit_windows
WHEN EXISTS(SELECT 1 FROM managed_receipts WHERE slot = NEW.slot)
    OR EXISTS(SELECT 1 FROM managed_audit_windows WHERE slot = NEW.slot)
BEGIN
    SELECT RAISE(ABORT, 'managed audit window already assigned');
END;

CREATE TRIGGER managed_retain_window BEFORE DELETE ON managed_audit_windows
BEGIN
    SELECT RAISE(ABORT, 'cannot remove managed audit window');
END;

CREATE TRIGGER managed_require_window BEFORE INSERT ON managed_receipts
WHEN NOT EXISTS(SELECT 1 FROM managed_audit_windows
    WHERE slot = NEW.slot AND accepted_ms = NEW.accepted_ms)
BEGIN
    SELECT RAISE(ABORT, 'missing managed audit window');
END;

CREATE TRIGGER managed_freeze_window BEFORE UPDATE ON managed_audit_windows
WHEN NEW.slot != OLD.slot OR NEW.accepted_ms != OLD.accepted_ms
    OR NEW.hours != OLD.hours OR NEW.expired < OLD.expired
BEGIN
    SELECT RAISE(ABORT, 'managed audit window changed');
END;
