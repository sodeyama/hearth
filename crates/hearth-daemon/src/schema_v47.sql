ALTER TABLE controller_audience ADD COLUMN owner_attempt_limit INTEGER
    CHECK (owner_attempt_limit BETWEEN 1 AND 2147483648);
