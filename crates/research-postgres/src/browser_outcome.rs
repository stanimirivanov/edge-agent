//! Current Research disclosure authority over exact retained outcome facts.
use super::{PostgresResearchStore, lifecycle, read_snapshot, storage, transaction};
use edgeagent_contracts::{
    Component, MessageEnvelope,
    browser_outcome_authorization::{
        Request,
        research::{Grant, Read, Subject},
    },
    evidence::{DailyEvidenceArtifact, EvidenceDigest, EvidenceId, EvidenceOutcome},
    research::ResearchRecord,
    research_acquisition::{DECIDED, ResearchEvidence},
};
use edgeagent_research_application::{
    lifecycle::validate,
    publication::{
        CommittedOutcome, PublicationError as Error, PublicationErrorKind as Kind, decode_decision,
    },
};
use sqlx::{Postgres, Transaction};

/// Apply after migration 0013 in the service-private schema.
pub const MIGRATION: &str = include_str!("../migrations/0014_browser_outcome_grants.sql");

/// One verified state observation. A matching second observation fences the
/// Research grant and lifecycle across the MarketData exchange.
#[derive(Eq, PartialEq)]
pub struct Current {
    revision: i64,
    pub market_request: Option<Request>,
}

struct Review {
    revision: i64,
    valid_from_ms: i64,
    expires_at_ms: i64,
    revoked: bool,
    actor: String,
}

fn invalid() -> Error {
    Error::new(Kind::Invalid)
}

async fn latest(tx: &mut Transaction<'_, Postgres>, read: &Read) -> Result<Option<Review>, Error> {
    let (kind, id, fact) = read.subject_key().map_err(|_| invalid())?;
    sqlx::query_as!(Review, r#"SELECT revision,valid_from_ms,expires_at_ms,revoked,actor::text AS "actor!"
        FROM edgeagent_browser_outcome_grants
        WHERE caller_scope=$1 AND audience=$2 AND browser_contract=$3 AND subject_kind=$4 AND request_id=$5 AND fact=$6
        ORDER BY revision DESC LIMIT 1"#,
        read.scope, read.audience.as_str(), read.browser_contract.as_str(), kind, id, fact)
        .fetch_optional(&mut **tx).await.map_err(storage)
}

async fn clock(tx: &mut Transaction<'_, Postgres>) -> Result<i64, Error> {
    sqlx::query_scalar!(
        r#"SELECT floor(extract(epoch FROM clock_timestamp())*1000)::bigint AS "now!""#
    )
    .fetch_one(&mut **tx)
    .await
    .map_err(storage)
}

impl PostgresResearchStore {
    /// Append the next audited grant or accept the schema owner's exact latest retry.
    pub async fn set_browser_outcome_grant(&self, grant: &Grant) -> Result<(), Error> {
        let read = &grant.read;
        let (kind, id, fact) = read.subject_key().map_err(|_| invalid())?;
        if grant.revision <= 0
            || grant.valid_from_ms < 0
            || grant.expires_at_ms <= grant.valid_from_ms
        {
            return Err(invalid());
        }
        let mut tx = transaction(&self.pool).await?;
        let actor = sqlx::query_scalar!(r#"SELECT session_user::text AS "actor!" FROM pg_namespace n JOIN pg_roles r ON r.oid=n.nspowner WHERE n.nspname=current_schema() AND r.rolname=session_user"#)
            .fetch_optional(&mut *tx).await.map_err(storage)?.ok_or_else(invalid)?;
        let lock = format!("browser-outcome-grant/{}", read.scope);
        sqlx::query!("SELECT pg_advisory_xact_lock(hashtextextended($1,0))", lock)
            .execute(&mut *tx)
            .await
            .map_err(storage)?;
        let next = match latest(&mut tx, read).await? {
            Some(last) => {
                if last.revision == grant.revision
                    && last.actor == actor
                    && last.valid_from_ms == grant.valid_from_ms
                    && last.expires_at_ms == grant.expires_at_ms
                    && last.revoked == grant.revoked
                {
                    return tx.commit().await.map_err(storage);
                }
                last.revision.checked_add(1)
            }
            None => Some(1),
        };
        if next != Some(grant.revision) {
            return Err(Error::new(Kind::Conflict));
        }
        sqlx::query!("INSERT INTO edgeagent_browser_outcome_grants(caller_scope,audience,browser_contract,subject_kind,request_id,fact,revision,valid_from_ms,expires_at_ms,revoked,actor) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,session_user)",
            read.scope, read.audience.as_str(), read.browser_contract.as_str(), kind, id, fact,
            grant.revision, grant.valid_from_ms, grant.expires_at_ms, grant.revoked)
            .execute(&mut *tx).await.map_err(storage)?;
        tx.commit().await.map_err(storage)
    }

    /// Read a matching current Research grant and exact retained state.
    /// Published outcomes require a separate fresh MarketData check.
    pub async fn current_browser_outcome(
        &self,
        read: &Read,
        operation: &EvidenceId,
    ) -> Result<Option<Current>, Error> {
        let (_, id, fact) = read.subject_key().map_err(|_| invalid())?;
        let mut tx = transaction(&self.pool).await?;
        sqlx::query!("SET TRANSACTION READ ONLY")
            .execute(&mut *tx)
            .await
            .map_err(storage)?;
        let grant_lock = format!("browser-outcome-grant/{}", read.scope);
        sqlx::query!(
            "SELECT pg_advisory_xact_lock_shared(hashtextextended($1,0))",
            grant_lock
        )
        .execute(&mut *tx)
        .await
        .map_err(storage)?;
        let Some(grant) = latest(&mut tx, read).await?.filter(|grant| !grant.revoked) else {
            return Ok(None);
        };
        let now = clock(&mut tx).await?;
        if !(grant.valid_from_ms..grant.expires_at_ms).contains(&now) {
            return Ok(None);
        }
        let (valid_from, valid_until, market_request) = if matches!(
            read.subject,
            Subject::Observation
        ) {
            (0, i64::MAX, None)
        } else {
            let lock = format!("research-lifecycle/{}", read.scope);
            sqlx::query!(
                "SELECT pg_advisory_xact_lock_shared(hashtextextended($1,0))",
                lock
            )
            .execute(&mut *tx)
            .await
            .map_err(storage)?;
            let Some(bytes) = sqlx::query_scalar!(
                "SELECT request FROM edgeagent_research_completions WHERE caller_scope=$1 AND request_id=$2",
                read.scope, id
            ).fetch_optional(&mut *tx).await.map_err(storage)? else {
                return Ok(None);
            };
            let ResearchRecord::Request(intent) =
                ResearchRecord::decode(&bytes).map_err(|_| invalid())?
            else {
                return Err(invalid());
            };
            if intent.scope != read.scope || intent.request_id != id {
                return Err(invalid());
            }
            let retained = read_snapshot(&mut tx, &intent)
                .await?
                .ok_or_else(invalid)?
                .receipt;
            match (&read.subject, retained.record()) {
                (Subject::Abstention { .. }, ResearchRecord::Abstention(_))
                    if retained.record().digest().map_err(|_| invalid())? == fact =>
                {
                    (intent.decision_at_ms, i64::MAX, None)
                }
                (subject, ResearchRecord::Artifact(artifact)) => {
                    let history = lifecycle::history(&mut tx, &read.scope, id).await?;
                    let facts = history
                        .into_iter()
                        .map(|(event, _)| event)
                        .collect::<Vec<_>>();
                    validate(artifact, &facts)?;
                    match (subject, facts.last()) {
                        (Subject::Lifecycle { .. }, Some(event))
                            if ResearchRecord::Lifecycle(event.clone())
                                .digest()
                                .map_err(|_| invalid())?
                                == fact =>
                        {
                            (event.effective_at_ms, i64::MAX, None)
                        }
                        (Subject::Artifact { digest, .. }, None)
                            if (intent.decision_at_ms..artifact.expires_at_ms).contains(&now)
                                && retained.record().digest().map_err(|_| invalid())? == fact =>
                        {
                            let request =
                                market_contribution(&mut tx, &retained, read, operation, digest)
                                    .await?;
                            (intent.decision_at_ms, artifact.expires_at_ms, Some(request))
                        }
                        _ => return Ok(None),
                    }
                }
                _ => return Ok(None),
            }
        };
        let now = clock(&mut tx).await?;
        tx.commit().await.map_err(storage)?;
        Ok(((valid_from..valid_until).contains(&now)
            && (grant.valid_from_ms..grant.expires_at_ms).contains(&now))
        .then_some(Current {
            revision: grant.revision,
            market_request,
        }))
    }
}

async fn market_contribution(
    tx: &mut Transaction<'_, Postgres>,
    retained: &CommittedOutcome,
    read: &Read,
    operation: &EvidenceId,
    artifact_digest: &EvidenceDigest,
) -> Result<Request, Error> {
    let ResearchRecord::Artifact(artifact) = retained.record() else {
        return Err(invalid());
    };
    let decision = decode_decision(retained.decision().ok_or_else(invalid)?)?;
    let publication = retained.publication();
    let cause = publication.extension("causationid").ok_or_else(invalid)?;
    let source = Component::MarketData.source_uri();
    let kind = DECIDED.message_type();
    let input = sqlx::query_scalar!(
        "SELECT envelope FROM edgeagent_message_inbox WHERE consumer_name='research-completion' AND message_source=$1 AND message_id=$2 AND message_type=$3",
        source, cause, kind
    ).fetch_optional(&mut **tx).await.map_err(storage)?.ok_or_else(invalid)?;
    let event = MessageEnvelope::from_json(&input).map_err(|_| invalid())?;
    let ResearchEvidence::Ready {
        request,
        decision: acquisition,
    } = ResearchEvidence::from_envelope(&event).map_err(|_| invalid())?
    else {
        return Err(invalid());
    };
    let EvidenceOutcome::Ready { object } = &acquisition.outcome else {
        return Err(invalid());
    };
    // The retained handoff supports one acquisition snapshot for the whole
    // request. Refuse an incomplete or multi-acquisition evidence census.
    if event.id() != cause
        || event.extension("correlationid") != publication.extension("correlationid")
        || event.to_json().map_err(|_| invalid())? != input
        || request != artifact.request
        || artifact.evidence.is_empty()
        || artifact
            .evidence
            .iter()
            .any(|item| item.digest != object.sha256.as_str())
    {
        return Err(invalid());
    }
    Ok(Request {
        operation: operation.clone(),
        scope: read.scope.clone(),
        request_id: request.request_id,
        artifact: artifact_digest.clone(),
        decision: EvidenceDigest::new(&decision.digest().map_err(|_| invalid())?)
            .map_err(|_| invalid())?,
        decision_at_ms: request.decision_at_ms,
        acquisition: acquisition.request.request.clone(),
        publication: DailyEvidenceArtifact::hash(&input),
        evidence: object.sha256.clone(),
        audience: read.audience.clone(),
        browser_contract: read.browser_contract.clone(),
    })
}
