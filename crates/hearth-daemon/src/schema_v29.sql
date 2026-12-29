CREATE TABLE introductions (
    id TEXT PRIMARY KEY,
    domain TEXT NOT NULL,
    peer_key TEXT NOT NULL,
    phase TEXT NOT NULL CHECK (phase IN ('pending','agreed','active','closed','expired')),
    expires INTEGER NOT NULL,
    transcript BLOB NOT NULL CHECK (length(transcript) BETWEEN 1 AND 16384)
) STRICT;

CREATE UNIQUE INDEX introductions_live_domain ON introductions(domain)
    WHERE phase IN ('pending','agreed','active');
CREATE UNIQUE INDEX introductions_live_key ON introductions(peer_key)
    WHERE phase IN ('pending','agreed','active');
CREATE INDEX introductions_pending ON introductions(expires)
    WHERE phase IN ('pending','agreed');
CREATE INDEX introductions_domain ON introductions(domain);
CREATE INDEX introductions_key ON introductions(peer_key);
