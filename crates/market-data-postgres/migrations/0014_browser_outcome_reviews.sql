CREATE TABLE edgeagent_browser_outcome_reviews (
    rights_scope VARCHAR(64) NOT NULL CHECK (rights_scope ~ '^[0-9a-f]{64}$' AND rights_scope <> repeat('0',64)),
    audience VARCHAR(32) NOT NULL CHECK (audience ~ '^[0-9a-f]{32}$' AND audience <> repeat('0',32)),
    browser_contract VARCHAR(64) NOT NULL CHECK (browser_contract ~ '^[0-9a-f]{64}$' AND browser_contract <> repeat('0',64)),
    revision BIGINT NOT NULL CHECK (revision > 0),
    decision TEXT NOT NULL CHECK (decision IN ('allow','deny','revoke')),
    agreement VARCHAR(32) NOT NULL CHECK (agreement ~ '^[0-9a-f]{32}$' AND agreement <> repeat('0',32)),
    valid_from_ms BIGINT NOT NULL CHECK (valid_from_ms >= 0),
    expires_at_ms BIGINT NOT NULL CHECK (expires_at_ms > valid_from_ms),
    actor NAME NOT NULL,
    recorded_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY (rights_scope, audience, browser_contract, revision)
);

CREATE FUNCTION edgeagent_guard_browser_outcome_review() RETURNS trigger
LANGUAGE plpgsql SET search_path = pg_catalog, pg_temp AS $$
DECLARE
    previous_revision BIGINT;
BEGIN
    IF TG_OP <> 'INSERT' OR NOT EXISTS (
        SELECT 1 FROM pg_namespace n JOIN pg_roles r ON r.oid=n.nspowner
        WHERE n.nspname=TG_TABLE_SCHEMA AND r.rolname=session_user
    ) THEN
        RAISE EXCEPTION 'browser outcome reviews require append by schema owner' USING ERRCODE = '42501';
    END IF;
    PERFORM pg_advisory_xact_lock(hashtextextended(
        'browser-outcome/' || NEW.rights_scope || '/' || NEW.audience || '/' || NEW.browser_contract, 0
    ));
    EXECUTE format(
        'SELECT coalesce(max(revision),0) FROM %I.edgeagent_browser_outcome_reviews WHERE rights_scope=$1 AND audience=$2 AND browser_contract=$3',
        TG_TABLE_SCHEMA
    ) INTO previous_revision USING NEW.rights_scope, NEW.audience, NEW.browser_contract;
    IF NEW.revision - 1 <> previous_revision THEN
        RAISE EXCEPTION 'browser outcome review revision conflict' USING ERRCODE = '40001';
    END IF;
    NEW.actor := session_user;
    NEW.recorded_at := clock_timestamp();
    RETURN NEW;
END;
$$;

CREATE TRIGGER edgeagent_guard_browser_outcome_review
    BEFORE INSERT OR UPDATE OR DELETE ON edgeagent_browser_outcome_reviews
    FOR EACH ROW EXECUTE FUNCTION edgeagent_guard_browser_outcome_review();
CREATE TRIGGER edgeagent_guard_browser_outcome_truncate
    BEFORE TRUNCATE ON edgeagent_browser_outcome_reviews
    FOR EACH STATEMENT EXECUTE FUNCTION edgeagent_guard_browser_outcome_review();
