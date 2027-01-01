ALTER TABLE managed_audit_windows ADD COLUMN draw_signature TEXT
    CHECK(draw_signature IS NULL OR length(CAST(draw_signature AS BLOB)) = 136);
ALTER TABLE managed_audit_windows ADD COLUMN legacy_draw BLOB
    CHECK(legacy_draw IS NULL OR (draw_signature IS NULL AND length(legacy_draw) BETWEEN 1 AND 1409));

UPDATE managed_audit_windows AS w SET legacy_draw = (
    SELECT r.draw FROM managed_receipts r WHERE r.slot=w.slot
        AND r.accepted_ms=w.accepted_ms AND length(r.draw) BETWEEN 1 AND 1409
);

CREATE TRIGGER managed_require_draw BEFORE INSERT ON managed_audit_windows
WHEN NEW.draw_signature IS NULL OR NEW.legacy_draw IS NOT NULL
BEGIN
    SELECT RAISE(ABORT, 'missing managed audit draw signature');
END;

CREATE TRIGGER managed_freeze_draw BEFORE UPDATE OF draw_signature, legacy_draw ON managed_audit_windows
BEGIN
    SELECT RAISE(ABORT, 'cannot change managed audit draw evidence');
END;
