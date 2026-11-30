//! Current MarketData browser-outcome review authority, separate from other purposes.
use super::{PostgresResearchEvidence, invalid};
use crate::retention;
use edgeagent_contracts::{
    browser_outcome_authorization::{Permit, Request},
    canonical_json_bytes,
    evidence::{
        DailyEvidenceArtifact, EvidenceDigest, EvidenceId, EvidenceObject, EvidenceOutcome,
    },
    research::ResearchRecord,
    research_acquisition::ResearchEvidence,
};
use edgeagent_market_data_application::{
    AdmissionRecord, BudgetError as Error, BudgetErrorKind as K, EvidenceAccess,
};
use serde_json::Value;
use sqlx::{Postgres, Transaction};

/// Bounded owner command. The acquisition selects the sealed rights scope.
pub struct BrowserOutcomeReview {
    audience: EvidenceId,
    browser_contract: EvidenceDigest,
    revision: i64,
    decision: String,
    agreement: EvidenceId,
    valid_from_ms: i64,
    expires_at_ms: i64,
}

impl BrowserOutcomeReview {
    /// Maximum owner review command size.
    pub const MAX_BYTES: usize = 1024;

    /// Decode exactly the canonical review fields with a final LF.
    /// # Errors
    /// Rejects unsupported fields, invalid times, or malformed encoding.
    pub fn decode(bytes: &[u8]) -> Result<Self, Error> {
        if bytes.len() > Self::MAX_BYTES {
            return Err(invalid());
        }
        let value: Value = serde_json::from_slice(bytes).map_err(|_| invalid())?;
        let mut canonical = canonical_json_bytes(&value).map_err(|_| invalid())?;
        canonical.push(b'\n');
        let fields = value
            .as_object()
            .filter(|fields| fields.len() == 7 && canonical == bytes)
            .ok_or_else(invalid)?;
        let text = |name| fields.get(name).and_then(Value::as_str).ok_or_else(invalid);
        let integer = |name| fields.get(name).and_then(Value::as_i64).ok_or_else(invalid);
        let review = Self {
            audience: EvidenceId::new(text("audience")?).map_err(|_| invalid())?,
            browser_contract: EvidenceDigest::new(text("browser_contract")?)
                .map_err(|_| invalid())?,
            revision: integer("revision")?,
            decision: text("decision")?.into(),
            agreement: EvidenceId::new(text("agreement")?).map_err(|_| invalid())?,
            valid_from_ms: integer("valid_from_ms")?,
            expires_at_ms: integer("expires_at_ms")?,
        };
        if review.revision <= 0
            || review.valid_from_ms < 0
            || review.expires_at_ms <= review.valid_from_ms
            || !review
                .browser_contract
                .as_str()
                .bytes()
                .any(|byte| byte != b'0')
            || !matches!(review.decision.as_str(), "allow" | "deny" | "revoke")
        {
            return Err(invalid());
        }
        Ok(review)
    }
}

struct ReviewKey<'a> {
    scope: &'a EvidenceDigest,
    audience: &'a EvidenceId,
    contract: &'a EvidenceDigest,
}

struct Latest {
    revision: i64,
    decision: String,
    agreement: String,
    valid_from_ms: i64,
    expires_at_ms: i64,
    actor: String,
}

impl ReviewKey<'_> {
    async fn lock(&self, tx: &mut Transaction<'_, Postgres>) -> Result<(), Error> {
        let key = format!(
            "browser-outcome/{}/{}/{}",
            self.scope.as_str(),
            self.audience.as_str(),
            self.contract.as_str()
        );
        sqlx::query!("SELECT pg_advisory_xact_lock(hashtextextended($1,0))", key)
            .execute(&mut **tx)
            .await
            .map_err(Error::storage)?;
        Ok(())
    }

    async fn latest(&self, tx: &mut Transaction<'_, Postgres>) -> Result<Option<Latest>, Error> {
        sqlx::query_as!(Latest, r#"SELECT revision,decision,agreement,valid_from_ms,expires_at_ms,actor::text AS "actor!"
            FROM edgeagent_browser_outcome_reviews WHERE rights_scope=$1 AND audience=$2 AND browser_contract=$3
            ORDER BY revision DESC LIMIT 1"#, self.scope.as_str(), self.audience.as_str(), self.contract.as_str())
            .fetch_optional(&mut **tx).await.map_err(Error::storage)
    }
}

fn denied() -> Error {
    Error::new(K::Denied)
}

impl PostgresResearchEvidence {
    /// Record the next audited review or accept an exact same-actor retry.
    /// # Errors
    /// Refuses foreign administrators, invalid admissions and conflicting revisions.
    pub async fn review_browser_outcome(
        &self,
        acquisition: &EvidenceId,
        review: &BrowserOutcomeReview,
    ) -> Result<(), Error> {
        let scope = self
            .owner_record(acquisition)
            .await?
            .browser_outcome_rights_scope()?;
        let key = ReviewKey {
            scope: &scope,
            audience: &review.audience,
            contract: &review.browser_contract,
        };
        let mut tx = self.tx().await?;
        let actor = sqlx::query_scalar!(r#"SELECT session_user::text AS "actor!" FROM pg_namespace n JOIN pg_roles r ON r.oid=n.nspowner WHERE n.nspname=current_schema() AND r.rolname=session_user"#)
            .fetch_optional(&mut *tx).await.map_err(Error::storage)?.ok_or_else(denied)?;
        key.lock(&mut tx).await?;
        if let Some(last) = key.latest(&mut tx).await? {
            if last.revision == review.revision
                && last.decision == review.decision
                && last.agreement == review.agreement.as_str()
                && last.valid_from_ms == review.valid_from_ms
                && last.expires_at_ms == review.expires_at_ms
                && last.actor == actor
            {
                return tx.commit().await.map_err(Error::storage);
            }
            if last.revision.checked_add(1) != Some(review.revision) {
                return Err(Error::new(K::Conflict));
            }
        } else if review.revision != 1 {
            return Err(Error::new(K::Conflict));
        }
        sqlx::query!("INSERT INTO edgeagent_browser_outcome_reviews(rights_scope,audience,browser_contract,revision,decision,agreement,valid_from_ms,expires_at_ms,actor) VALUES($1,$2,$3,$4,$5,$6,$7,$8,session_user)",
            scope.as_str(), review.audience.as_str(), review.browser_contract.as_str(), review.revision,
            review.decision, review.agreement.as_str(), review.valid_from_ms, review.expires_at_ms)
            .execute(&mut *tx).await.map_err(Error::storage)?;
        tx.commit().await.map_err(Error::storage)
    }

    async fn browser_subject(
        tx: &mut Transaction<'_, Postgres>,
        request: &Request,
    ) -> Result<(AdmissionRecord, EvidenceObject), Error> {
        Self::fence_identity(tx, &request.scope, &request.request_id).await?;
        let intent = sqlx::query_scalar!("SELECT request FROM edgeagent_research_evidence WHERE caller_scope=$1 AND request_id=$2",
            request.scope, request.request_id).fetch_optional(&mut **tx).await.map_err(Error::storage)?.ok_or_else(denied)?;
        let ResearchRecord::Request(intent) =
            ResearchRecord::decode(&intent).map_err(|_| invalid())?
        else {
            return Err(invalid());
        };
        if intent.scope != request.scope
            || intent.request_id != request.request_id
            || intent.decision_at_ms != request.decision_at_ms
        {
            return Err(denied());
        }
        let retained = Self::read(tx, &intent).await?;
        let event = retained.publication.ok_or_else(denied)?;
        let ResearchEvidence::Ready { decision, .. } =
            ResearchEvidence::from_envelope(&event).map_err(|_| invalid())?
        else {
            return Err(denied());
        };
        let EvidenceOutcome::Ready { object } = decision.outcome else {
            return Err(denied());
        };
        if decision.request != *retained.admission.command()
            || decision.request.request != request.acquisition
            || object.sha256 != request.evidence
            || DailyEvidenceArtifact::hash(&event.to_json().map_err(|_| invalid())?)
                != request.publication
        {
            return Err(denied());
        }
        Ok((retained.admission, object))
    }

    /// Resolve authenticated retained metadata for an owner-local storage check.
    /// # Errors
    /// Refuses missing, foreign, or corrupt evidence. This does not authorize disclosure.
    pub async fn browser_outcome_evidence(
        &self,
        request: &Request,
    ) -> Result<(AdmissionRecord, EvidenceObject), Error> {
        request.canonical_bytes().map_err(|_| invalid())?;
        let mut tx = self.tx().await?;
        let subject = Self::browser_subject(&mut tx, request).await?;
        tx.commit().await.map_err(Error::storage)?;
        Ok(subject)
    }

    /// Check the current review, rights and retention after verifying storage locally.
    /// Research authenticates the artifact and decision bindings independently.
    /// # Errors
    /// Refuses stale, denied, foreign, unusable or unavailable authority.
    pub async fn browser_outcome_permit(
        &self,
        request: &Request,
        access: &impl EvidenceAccess,
    ) -> Result<Permit, Error> {
        request.canonical_bytes().map_err(|_| invalid())?;
        let admission = self.owner_record(&request.acquisition).await?;
        let scope = admission.browser_outcome_rights_scope()?;
        let key = ReviewKey {
            scope: &scope,
            audience: &request.audience,
            contract: &request.browser_contract,
        };
        let mut tx = self.tx().await?;
        retention::active(&mut tx, &admission).await?;
        retention::guard_request(&mut tx, &request.acquisition).await?;
        let (retained, object) = Self::browser_subject(&mut tx, request).await?;
        if retained != admission {
            return Err(denied());
        }
        retention::registered(&mut tx, &admission, &object).await?;
        key.lock(&mut tx).await?;
        let review = key.latest(&mut tx).await?.ok_or_else(denied)?;
        access
            .authorize(&object)
            .map_err(|cause| Error::with_source(K::Denied, cause))?;
        let checked_at_ms = sqlx::query_scalar!(
            r#"SELECT floor(extract(epoch FROM clock_timestamp())*1000)::bigint AS "now!""#
        )
        .fetch_one(&mut *tx)
        .await
        .map_err(Error::storage)?;
        if review.decision != "allow" || checked_at_ms < review.valid_from_ms {
            return Err(denied());
        }
        let retention_until_ms = object
            .delete_by
            .seconds
            .checked_mul(1000)
            .and_then(|ms| ms.checked_add(i64::from(object.delete_by.nanos / 1_000_000)))
            .ok_or_else(invalid)?
            .min(admission.delete_by_ms()?);
        let permit = Permit {
            request: request.clone(),
            rights_scope: scope,
            review_revision: review.revision,
            checked_at_ms,
            expires_at_ms: review.expires_at_ms.min(retention_until_ms),
            review_until_ms: review.expires_at_ms,
            retention_until_ms,
        };
        permit.bind(request, checked_at_ms).map_err(|_| denied())?;
        tx.commit().await.map_err(Error::storage)?;
        Ok(permit)
    }
}
