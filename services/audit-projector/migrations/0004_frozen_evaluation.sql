CREATE TABLE edgeagent_evaluation_plans (
    caller_scope VARCHAR(64) NOT NULL,
    plan_digest BYTEA NOT NULL CHECK (octet_length(plan_digest) = 32),
    plan BYTEA NOT NULL CHECK (octet_length(plan) BETWEEN 1 AND 8192),
    registered_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CHECK (plan_digest = sha256(plan)),
    PRIMARY KEY (caller_scope, plan_digest)
);

CREATE TABLE edgeagent_evaluation_reports (
    caller_scope VARCHAR(64) NOT NULL,
    plan_digest BYTEA NOT NULL,
    report BYTEA NOT NULL CHECK (octet_length(report) BETWEEN 1 AND 65536),
    report_digest BYTEA NOT NULL CHECK (report_digest = sha256(report)),
    PRIMARY KEY (caller_scope, plan_digest),
    FOREIGN KEY (caller_scope, plan_digest)
        REFERENCES edgeagent_evaluation_plans(caller_scope, plan_digest)
);
