CREATE TABLE edgeagent_account_views (
    caller_scope VARCHAR(64) NOT NULL,
    account CHAR(32) NOT NULL,
    revision BIGINT NOT NULL CHECK (revision BETWEEN 0 AND 8192),
    checkpoint BYTEA NOT NULL CHECK (octet_length(checkpoint) BETWEEN 32 AND 3145728),
    PRIMARY KEY (caller_scope, account)
);
