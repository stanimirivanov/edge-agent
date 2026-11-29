-- Preserve legacy audit bytes. Older rows cannot supply an evaluation checkpoint.
ALTER TABLE simulation_account_audit
    ADD COLUMN evaluation_checkpoint BYTEA,
    ADD COLUMN evaluation_binding BYTEA,
    ADD CONSTRAINT simulation_account_audit_evaluation_pair CHECK (
        (evaluation_checkpoint IS NULL AND evaluation_binding IS NULL)
        OR (evaluation_checkpoint IS NOT NULL AND evaluation_binding IS NOT NULL
            AND octet_length(evaluation_checkpoint) BETWEEN 1 AND 4096
            AND octet_length(evaluation_binding) = 32)
    );
