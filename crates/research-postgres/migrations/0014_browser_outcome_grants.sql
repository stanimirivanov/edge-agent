CREATE TABLE edgeagent_browser_outcome_grants (
    caller_scope VARCHAR(64) NOT NULL CHECK (caller_scope ~ '^[A-Za-z0-9._-]{1,64}$' AND caller_scope NOT IN ('.','..')),
    audience VARCHAR(32) NOT NULL CHECK (audience ~ '^[0-9a-f]{32}$' AND audience <> repeat('0',32)),
    browser_contract VARCHAR(64) NOT NULL CHECK (browser_contract ~ '^[0-9a-f]{64}$' AND browser_contract <> repeat('0',64)),
    subject_kind TEXT NOT NULL CHECK (subject_kind IN ('observation','artifact','abstention','lifecycle')),
    request_id VARCHAR(64) NOT NULL,
    fact VARCHAR(64) NOT NULL,
    revision BIGINT NOT NULL CHECK (revision > 0),
    valid_from_ms BIGINT NOT NULL CHECK (valid_from_ms >= 0),
    expires_at_ms BIGINT NOT NULL CHECK (expires_at_ms > valid_from_ms),
    revoked BOOLEAN NOT NULL,
    actor NAME NOT NULL,
    recorded_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CHECK ((subject_kind='observation' AND request_id='' AND fact='') OR
           (subject_kind<>'observation' AND request_id ~ '^[A-Za-z0-9._-]{1,64}$'
            AND request_id NOT IN ('.','..') AND fact ~ '^[0-9a-f]{64}$' AND fact <> repeat('0',64))),
    PRIMARY KEY (caller_scope,audience,browser_contract,subject_kind,request_id,fact,revision)
);

CREATE FUNCTION edgeagent_guard_browser_outcome_grant() RETURNS trigger
LANGUAGE plpgsql SET search_path = pg_catalog, pg_temp AS $$
DECLARE
    previous_revision BIGINT;
BEGIN
    IF TG_OP <> 'INSERT' OR NOT EXISTS (
        SELECT 1 FROM pg_namespace n JOIN pg_roles r ON r.oid=n.nspowner
        WHERE n.nspname=TG_TABLE_SCHEMA AND r.rolname=session_user
    ) THEN
        RAISE EXCEPTION 'browser outcome grants require append by schema owner' USING ERRCODE='42501';
    END IF;
    PERFORM pg_advisory_xact_lock(hashtextextended('browser-outcome-grant/' || NEW.caller_scope,0));
    EXECUTE format(
        'SELECT coalesce(max(revision),0) FROM %I.edgeagent_browser_outcome_grants
         WHERE caller_scope=$1 AND audience=$2 AND browser_contract=$3 AND subject_kind=$4 AND request_id=$5 AND fact=$6',
        TG_TABLE_SCHEMA
    ) INTO previous_revision USING NEW.caller_scope,NEW.audience,NEW.browser_contract,NEW.subject_kind,NEW.request_id,NEW.fact;
    IF NEW.revision - 1 <> previous_revision THEN
        RAISE EXCEPTION 'browser outcome grant revision conflict' USING ERRCODE='40001';
    END IF;
    NEW.actor := session_user;
    NEW.recorded_at := clock_timestamp();
    RETURN NEW;
END;
$$;
CREATE TRIGGER edgeagent_guard_browser_outcome_grant
    BEFORE INSERT OR UPDATE OR DELETE ON edgeagent_browser_outcome_grants
    FOR EACH ROW EXECUTE FUNCTION edgeagent_guard_browser_outcome_grant();
CREATE TRIGGER edgeagent_guard_browser_outcome_grant_truncate
    BEFORE TRUNCATE ON edgeagent_browser_outcome_grants
    FOR EACH STATEMENT EXECUTE FUNCTION edgeagent_guard_browser_outcome_grant();
