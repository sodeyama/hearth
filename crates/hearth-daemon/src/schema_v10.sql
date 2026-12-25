-- Who may give the next score of a text, besides members who did not write it: its writer,
-- and members of peers (RFC-0006 §3, RFC-0008 §5.1).
ALTER TABLE shards ADD COLUMN writer_may_score INTEGER NOT NULL DEFAULT 0;
ALTER TABLE shards ADD COLUMN peers_may_score INTEGER NOT NULL DEFAULT 0;
-- Peers do not give the next score of an audit that is under way.
UPDATE shards SET writer_may_score = 1
WHERE phase = 'audit' AND EXISTS (
    SELECT 1 FROM leases WHERE leases.job_id = shards.job_id
    AND leases.shard_index = shards.shard_index AND scoring AND state = 'submitted');
