-- A score has a second number since audits look for copies (RFC-0006). Older ones
-- count as not having found any.
UPDATE leases
SET receipt = json_set(
    receipt,
    '$.scores',
    json((
        SELECT json_group_array(json_array(value, 0.0) ORDER BY key)
        FROM json_each(leases.receipt, '$.scores')
    ))
)
WHERE json_array_length(receipt, '$.scores') > 0;
