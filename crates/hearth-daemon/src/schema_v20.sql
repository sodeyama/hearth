-- A message survives a crash between the worker's success and the peer's.
CREATE TABLE relay_queue (
    lease_id    TEXT PRIMARY KEY REFERENCES relays(lease_id),
    peer        TEXT NOT NULL,
    next_try    INTEGER NOT NULL
) STRICT, WITHOUT ROWID;
CREATE INDEX relay_due ON relay_queue (peer, next_try);

-- A verdict can reach us before the reply to a receipt.
CREATE TRIGGER finish_relay AFTER UPDATE OF state ON borrowed_leases
WHEN NEW.state NOT IN ('held', 'delivered')
BEGIN
    DELETE FROM relay_queue WHERE peer = NEW.peer AND lease_id = NEW.lease_id;
END;
