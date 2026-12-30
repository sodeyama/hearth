CREATE TABLE controller_audience (
    slot INTEGER PRIMARY KEY CHECK (slot = 1),
    domain TEXT,
    partners BLOB
) STRICT;

INSERT INTO controller_audience(slot)
    SELECT 1 FROM pragma_user_version WHERE user_version > 0;
