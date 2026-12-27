-- Status polls must not wait for a large download.
ALTER TABLE peer_publications ADD COLUMN next_download INTEGER NOT NULL DEFAULT 0;
CREATE INDEX peer_files_due ON peer_publications (next_download)
    WHERE state = 'pending' AND claim IS NOT NULL;

CREATE INDEX peer_jobs_still_open ON peer_publications (first_at)
    WHERE state = 'pending' AND deadline IS NULL;
CREATE INDEX peer_reports_due ON peer_publications (peer, deadline)
    WHERE state = 'pending' AND claim IS NULL;
