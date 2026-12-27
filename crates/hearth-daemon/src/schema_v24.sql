-- A late file check may refer to an old report. Keep the reason until
-- a signed status tells us whether the requester corrected that report.
ALTER TABLE peer_publications ADD COLUMN refuted TEXT;
ALTER TABLE peer_publications ADD COLUMN status_error TEXT;
CREATE INDEX peer_refutations ON peer_publications (peer)
    WHERE state = 'pending' AND refuted IS NOT NULL;
