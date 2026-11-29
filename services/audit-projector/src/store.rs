//! Atomic projector checkpoint/inbox/progress; only this service's private tables.
use crate::error::{Error, Kind};
use edgeagent_audit_domain::{
    ReplayError, ReplayOutcome,
    research::{ResearchProjection, ResearchStatus},
};
use edgeagent_contracts::{
    MessageEnvelope,
    explanation::{Companion, RECORDED},
    research::{ResearchRecord, ResearchRequest},
};
use edgeagent_inbox_postgres::{DeliveryDisposition, InboxErrorKind, PostgresInbox};
use edgeagent_research_application::publication::{self, CommittedOutcome};
/// Apply explicitly with all inbox migrations in a private projector schema.
pub const MIGRATIONS: [&str; 4] = [
    include_str!("../migrations/0001_research_projection.sql"),
    include_str!("../migrations/0002_explanation_checkpoint.sql"),
    include_str!("../migrations/0003_account_projection.sql"),
    include_str!("../migrations/0004_frozen_evaluation.sql"),
];
/// Internal query snapshot. Revision is local view revision, not a stream watermark.
#[derive(serde::Serialize)]
pub struct View {
    /// Configured caller scope.
    pub scope: String,
    /// Immutable scoped request ID.
    pub request_id: String,
    /// Local pending/terminal projection revision.
    pub projection_revision: u64,
    /// pending/artifact/abstained/gap observation.
    pub status: &'static str,
    /// Latest successfully applied delivery key; opaque, not globally ordered.
    pub applied_delivery_key: Option<String>,
    #[serde(skip)]
    outcome: Option<Vec<u8>>,
    /// Last consecutive owner lifecycle fact, absent on original views.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lifecycle: Option<edgeagent_contracts::research::ResearchLifecycle>,
    /// Digest of observed historical provenance, never a current approval claim.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub decision: Option<String>,
    #[serde(skip)]
    provenance: Option<Vec<u8>>,
    #[serde(skip)]
    explanation: Option<Vec<u8>>,
}
impl View {
    pub(crate) fn status_bytes(mut self) -> Result<Vec<u8>, serde_json::Error> {
        // The v1 status contract counts terminal, provenance and lifecycle facts.
        self.projection_revision -= u64::from(self.explanation.is_some());
        serde_json::to_vec(&self)
    }

    /// Exact canonical terminal bytes; None when pending or gapped.
    /// Exact canonical historical companion, absent when unobserved/gapped.
    pub fn provenance_bytes(&self) -> Option<&[u8]> {
        self.provenance.as_deref()
    }
    pub fn outcome_bytes(&self) -> Option<&[u8]> {
        self.outcome.as_deref()
    }
}
/// One local operator scope bound to a projector-owned database pool.
pub struct ProjectionStore {
    pool: sqlx::PgPool,
    scope: String,
}
/// Strict scoped identifier shared by config and bounded query paths.
pub fn token(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}
fn request(record: &ResearchRecord) -> Result<&ResearchRequest, Error> {
    match record {
        ResearchRecord::Request(r) => Ok(r),
        ResearchRecord::Artifact(a) => Ok(&a.request),
        ResearchRecord::Abstention(a) => Ok(&a.request),
        _ => Err(Error::new(Kind::Invalid)),
    }
}
/// Validate the exact Research owner terminal publication before database work.
pub fn terminal(envelope: &MessageEnvelope) -> Result<ResearchRecord, Error> {
    let record: ResearchRecord = envelope
        .payload()
        .map_err(|e| Error::caused(Kind::Invalid, e))?;
    let bytes = record
        .canonical_bytes()
        .map_err(|e| Error::caused(Kind::Invalid, e))?;
    let envelope_bytes = envelope
        .to_json()
        .map_err(|e| Error::caused(Kind::Invalid, e))?;
    CommittedOutcome::decode(&bytes, &envelope_bytes)
        .map_err(|e| Error::caused(Kind::Invalid, e))?;
    Ok(record)
}
fn restore(
    scope: &str,
    id: &str,
    bytes: &[u8],
    checkpoint: &[u8],
) -> Result<ResearchProjection, Error> {
    let ResearchRecord::Request(request) =
        ResearchRecord::decode(bytes).map_err(|e| Error::caused(Kind::Corrupt, e))?
    else {
        return Err(Error::new(Kind::Corrupt));
    };
    if request.scope != scope || request.request_id != id {
        return Err(Error::new(Kind::Corrupt));
    }
    ResearchProjection::restore(request, checkpoint).map_err(|e| Error::caused(Kind::Corrupt, e))
}
impl ProjectionStore {
    /// Bind an explicitly prepared private pool; no schema changes or connections occur.
    pub fn new(pool: sqlx::PgPool, scope: String) -> Result<Self, Error> {
        if !token(&scope) {
            return Err(Error::new(Kind::Scope));
        }
        Ok(Self { pool, scope })
    }
    /// Trusted fixed local scope, never inferred from a query/body authority claim.
    pub fn scope(&self) -> &str {
        &self.scope
    }
    async fn tx(&self) -> Result<sqlx::Transaction<'_, sqlx::Postgres>, Error> {
        let mut tx = self.pool.begin().await?;
        sqlx::query!("SET TRANSACTION ISOLATION LEVEL READ COMMITTED")
            .execute(&mut *tx)
            .await?;
        sqlx::query!("SET LOCAL lock_timeout = '5s'")
            .execute(&mut *tx)
            .await?;
        sqlx::query!("SET LOCAL statement_timeout = '15s'")
            .execute(&mut *tx)
            .await?;
        Ok(tx)
    }
    async fn seed(
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        view: &ResearchProjection,
    ) -> Result<(), Error> {
        let request = view.request();
        let bytes = ResearchRecord::Request(request.clone())
            .canonical_bytes()
            .map_err(|e| Error::caused(Kind::Invalid, e))?;
        let checkpoint = view.checkpoint()?;
        sqlx::query!("INSERT INTO edgeagent_research_views(caller_scope,request_id,request,checkpoint) VALUES($1,$2,$3,$4) ON CONFLICT(caller_scope,request_id) DO NOTHING",request.scope,request.request_id,bytes,checkpoint).execute(&mut **tx).await?;
        Ok(())
    }
    /// Track an independently trusted request as pending; does not assert owner acceptance.
    pub async fn track(&self, request: ResearchRequest) -> Result<(), Error> {
        let view = ResearchProjection::new(request)?;
        let req = view.request();
        if req.scope != self.scope {
            return Err(Error::new(Kind::Scope));
        }
        let mut tx = self.tx().await?;
        Self::seed(&mut tx, &view).await?;
        let row=sqlx::query!("SELECT request,checkpoint FROM edgeagent_research_views WHERE caller_scope=$1 AND request_id=$2 FOR UPDATE",req.scope,req.request_id).fetch_one(&mut *tx).await?;
        let retained = restore(&req.scope, &req.request_id, &row.request, &row.checkpoint)?;
        if retained.request() != req {
            return Err(Error::new(Kind::Conflict));
        }
        tx.commit().await?;
        Ok(())
    }
    async fn gap(
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        scope: &str,
        id: &str,
        bytes: &[u8],
        key: &str,
    ) -> Result<(), Error> {
        sqlx::query!("UPDATE edgeagent_research_views SET gap_envelope=COALESCE(gap_envelope,$3),gap_delivery_key=COALESCE(gap_delivery_key,$4) WHERE caller_scope=$1 AND request_id=$2",scope,id,bytes,key).execute(&mut **tx).await?;
        Ok(())
    }
    /// Commit checkpoint, inbox and applied-delivery marker atomically. A committed gap
    /// retains unresolved input without advancing successful progress or consuming it.
    pub async fn project(
        &self,
        envelope: &MessageEnvelope,
        key: &str,
    ) -> Result<ReplayOutcome, Error> {
        edgeagent_messaging::DeliveryMessageKey::new(key)
            .map_err(|e| Error::caused(Kind::Invalid, e))?;
        let explanation = (envelope.message_type() == RECORDED.message_type())
            .then(|| Companion::decode_publication(envelope))
            .transpose()
            .map_err(|e| Error::caused(Kind::Invalid, e))?;
        let decision = (envelope.message_type() == publication::DECISION.message_type())
            .then(|| publication::decode_decision(envelope))
            .transpose()
            .map_err(|e| Error::caused(Kind::Invalid, e))?;
        let record = if explanation.is_some() || decision.is_some() {
            None
        } else if envelope.message_type()
            == edgeagent_research_application::lifecycle::CHANGED.message_type()
        {
            Some(ResearchRecord::Lifecycle(
                edgeagent_research_application::lifecycle::decode(envelope)
                    .map_err(|e| Error::caused(Kind::Invalid, e))?,
            ))
        } else {
            Some(terminal(envelope)?)
        };
        let seed = match (&decision, &record) {
            (Some(decision), _) => Some(&decision.request),
            (_, Some(ResearchRecord::Lifecycle(_)) | None) => None,
            (_, Some(record)) => Some(request(record)?),
        };
        let (scope_key, request_key) = if let Some(req) = seed {
            (req.scope.clone(), req.request_id.clone())
        } else if let Some(ResearchRecord::Lifecycle(change)) = &record {
            (change.scope.clone(), change.request_id.clone())
        } else {
            let anchor = &explanation
                .as_ref()
                .ok_or_else(|| Error::new(Kind::Invalid))?
                .binding
                .anchor;
            let (scope, id) = envelope
                .partition_key()
                .and_then(|key| key.strip_prefix("research-request/"))
                .and_then(|key| key.split_once('/'))
                .filter(|(scope, id)| *scope == anchor.scope && token(id))
                .ok_or_else(|| Error::new(Kind::Invalid))?;
            (scope.to_owned(), id.to_owned())
        };
        let (scope, id) = (scope_key.as_str(), request_key.as_str());
        if scope != self.scope {
            return Err(Error::new(Kind::Scope));
        }
        let bytes = envelope
            .to_json()
            .map_err(|e| Error::caused(Kind::Invalid, e))?;
        let mut tx = self.tx().await?;
        if let Some(req) = seed {
            Self::seed(&mut tx, &ResearchProjection::new(req.clone())?).await?;
        }
        let row=sqlx::query!("SELECT request,checkpoint,applied_delivery_key,gap_envelope FROM edgeagent_research_views WHERE caller_scope=$1 AND request_id=$2 FOR UPDATE",scope,id).fetch_optional(&mut *tx).await?.ok_or_else(||Error::new(Kind::Gap))?;
        let mut view = restore(scope, id, &row.request, &row.checkpoint)?;
        // A missing lifecycle predecessor may be backfilled; owner conflicts stay blocked.
        let recoverable_gap = row.gap_envelope.as_ref().is_some_and(|bytes| {
            if view.outcome_bytes().is_none()
                && MessageEnvelope::from_json(bytes)
                    .ok()
                    .is_some_and(|e| publication::decode_decision(&e).is_ok())
            {
                return true;
            }
            MessageEnvelope::from_json(bytes)
                .ok()
                .and_then(|e| edgeagent_research_application::lifecycle::decode(&e).ok())
                .is_some_and(|e| {
                    e.revision > view.lifecycle_records().len() as u64 + 1
                        || view.outcome_bytes().is_none()
                })
        });
        let resolving_gap = row.gap_envelope.as_ref() == Some(&bytes);
        if row.gap_envelope.is_some() && !recoverable_gap && !resolving_gap {
            tx.commit().await?;
            return Err(Error::new(Kind::Gap));
        }
        let was_pending = view.revision() == 0;
        if was_pending != row.applied_delivery_key.is_none() {
            return Err(Error::new(Kind::Corrupt));
        }
        let applied = if let Some(explanation) = explanation {
            let artifact = explanation.binding.anchor.artifact.clone();
            let applied = view.apply_explanation(explanation)?;
            let source = edgeagent_contracts::Component::Research.source_uri();
            let proof=sqlx::query!("SELECT envelope,message_type FROM edgeagent_message_inbox WHERE consumer_name='research-projector' AND message_source=$1 AND message_id=$2",source,artifact).fetch_optional(&mut *tx).await?.ok_or_else(||Error::new(Kind::Corrupt))?;
            let original = MessageEnvelope::from_json(&proof.envelope)
                .map_err(|e| Error::caused(Kind::Corrupt, e))?;
            let original_bytes = terminal(&original)
                .map_err(|e| Error::caused(Kind::Corrupt, e))?
                .canonical_bytes()
                .map_err(|e| Error::caused(Kind::Corrupt, e))?;
            if proof.message_type != original.message_type()
                || Some(original_bytes.as_slice()) != view.outcome_bytes()
            {
                return Err(Error::new(Kind::Corrupt));
            }
            if original.partition_key() != envelope.partition_key()
                || ["correlationid", "traceparent", "tracestate"]
                    .iter()
                    .any(|key| original.extension(key) != envelope.extension(key))
            {
                return Err(Error::new(Kind::Invalid));
            }
            applied
        } else {
            match if let Some(decision) = decision {
                view.apply_provenance(decision)
            } else {
                view.apply(record.ok_or_else(|| Error::new(Kind::Invalid))?)
            } {
                Ok(value) => value,
                Err(error @ (ReplayError::Conflict | ReplayError::Gap)) => {
                    Self::gap(&mut tx, scope, id, &bytes, key).await?;
                    tx.commit().await?;
                    return Err(Error::caused(Kind::Gap, error));
                }
                Err(error) => return Err(error.into()),
            }
        };
        let disposition = match PostgresInbox
            .record_delivery(
                &mut tx,
                "research-projector",
                &publication::registry().map_err(|e| Error::caused(Kind::Invalid, e))?,
                envelope,
            )
            .await
        {
            Ok(value) => value,
            Err(error) if error.kind() == InboxErrorKind::MessageIdentityConflict => {
                tx.rollback().await?;
                if envelope.message_type() == RECORDED.message_type() {
                    return Err(Error::caused(Kind::Conflict, error));
                }
                let mut diagnostic = self.tx().await?;
                Self::gap(&mut diagnostic, scope, id, &bytes, key).await?;
                diagnostic.commit().await?;
                return Err(Error::caused(Kind::Gap, error));
            }
            Err(error) => return Err(Error::caused(Kind::Storage, error)),
        };
        let first_delivery = disposition == DeliveryDisposition::FirstDelivery;
        if envelope.message_type() == RECORDED.message_type()
            && first_delivery != (applied == ReplayOutcome::Applied)
        {
            return Err(Error::new(Kind::Corrupt));
        }
        if first_delivery {
            let checkpoint = view.checkpoint()?;
            sqlx::query!("UPDATE edgeagent_research_views SET checkpoint=$3,applied_delivery_key=$4 WHERE caller_scope=$1 AND request_id=$2",scope,id,checkpoint,key).execute(&mut *tx).await?;
        } else if was_pending || row.applied_delivery_key.is_none() {
            return Err(Error::new(Kind::Corrupt));
        }
        if resolving_gap {
            sqlx::query!("UPDATE edgeagent_research_views SET gap_envelope=NULL,gap_delivery_key=NULL WHERE caller_scope=$1 AND request_id=$2",scope,id).execute(&mut *tx).await?;
        }
        tx.commit().await?;
        Ok(applied)
    }
    /// Read one internally scoped snapshot; None means not observed, never rejection.
    pub async fn get(&self, scope: &str, id: &str) -> Result<Option<View>, Error> {
        if scope != self.scope {
            return Err(Error::new(Kind::Scope));
        }
        if !token(id) {
            return Err(Error::new(Kind::Invalid));
        }
        let row=sqlx::query!("SELECT request,checkpoint,applied_delivery_key,gap_envelope FROM edgeagent_research_views WHERE caller_scope=$1 AND request_id=$2",scope,id).fetch_optional(&self.pool).await?;
        let Some(row) = row else {
            return Ok(None);
        };
        let view = restore(scope, id, &row.request, &row.checkpoint)?;
        if (view.revision() == 0) != row.applied_delivery_key.is_none() {
            return Err(Error::new(Kind::Corrupt));
        }
        if let Some(key) = &row.applied_delivery_key {
            edgeagent_messaging::DeliveryMessageKey::new(key)
                .map_err(|e| Error::caused(Kind::Corrupt, e))?;
        }
        if let Some(outcome) = view.outcome_bytes() {
            let id = ResearchRecord::decode(outcome)
                .map_err(|e| Error::caused(Kind::Corrupt, e))?
                .digest()
                .map_err(|e| Error::caused(Kind::Corrupt, e))?;
            let source = edgeagent_contracts::Component::Research.source_uri();
            let proof=sqlx::query!("SELECT envelope,message_type FROM edgeagent_message_inbox WHERE consumer_name='research-projector' AND message_source=$1 AND message_id=$2",source,id).fetch_optional(&self.pool).await?.ok_or_else(||Error::new(Kind::Corrupt))?;
            let envelope = MessageEnvelope::from_json(&proof.envelope)
                .map_err(|e| Error::caused(Kind::Corrupt, e))?;
            if proof.message_type != envelope.message_type()
                || terminal(&envelope)
                    .map_err(|e| Error::caused(Kind::Corrupt, e))?
                    .canonical_bytes()
                    .map_err(|e| Error::caused(Kind::Corrupt, e))?
                    != outcome
            {
                return Err(Error::new(Kind::Corrupt));
            }
        }
        let mut lifecycle = None;
        for bytes in view.lifecycle_records() {
            let record =
                ResearchRecord::decode(bytes).map_err(|e| Error::caused(Kind::Corrupt, e))?;
            let id = record
                .digest()
                .map_err(|e| Error::caused(Kind::Corrupt, e))?;
            let source = edgeagent_contracts::Component::Research.source_uri();
            let proof=sqlx::query!("SELECT envelope,message_type FROM edgeagent_message_inbox WHERE consumer_name='research-projector' AND message_source=$1 AND message_id=$2",source,id).fetch_optional(&self.pool).await?.ok_or_else(||Error::new(Kind::Corrupt))?;
            let envelope = MessageEnvelope::from_json(&proof.envelope)
                .map_err(|e| Error::caused(Kind::Corrupt, e))?;
            let event = edgeagent_research_application::lifecycle::decode(&envelope)
                .map_err(|e| Error::caused(Kind::Corrupt, e))?;
            if proof.message_type != envelope.message_type()
                || ResearchRecord::Lifecycle(event.clone())
                    .canonical_bytes()
                    .map_err(|e| Error::caused(Kind::Corrupt, e))?
                    != *bytes
            {
                return Err(Error::new(Kind::Corrupt));
            }
            lifecycle = Some(event);
        }
        let mut decision = None;
        if let Some(bytes) = view.provenance_bytes() {
            let record = edgeagent_contracts::research_decision::DecisionProvenance::decode(bytes)
                .map_err(|e| Error::caused(Kind::Corrupt, e))?;
            let id = record
                .digest()
                .map_err(|e| Error::caused(Kind::Corrupt, e))?;
            let source = edgeagent_contracts::Component::Research.source_uri();
            let proof=sqlx::query!("SELECT envelope,message_type FROM edgeagent_message_inbox WHERE consumer_name='research-projector' AND message_source=$1 AND message_id=$2",source,id).fetch_optional(&self.pool).await?.ok_or_else(||Error::new(Kind::Corrupt))?;
            let envelope = MessageEnvelope::from_json(&proof.envelope)
                .map_err(|e| Error::caused(Kind::Corrupt, e))?;
            if proof.message_type != envelope.message_type()
                || publication::decode_decision(&envelope)
                    .map_err(|e| Error::caused(Kind::Corrupt, e))?
                    .canonical_bytes()
                    .map_err(|e| Error::caused(Kind::Corrupt, e))?
                    != bytes
            {
                return Err(Error::new(Kind::Corrupt));
            }
            decision = Some(id);
        }
        let gap = row.gap_envelope.is_some();
        Ok(Some(View {
            scope: scope.into(),
            request_id: id.into(),
            projection_revision: view.revision(),
            explanation: view.explanation_bytes().map(<[u8]>::to_vec),
            status: if gap {
                "gap"
            } else {
                match view.status() {
                    ResearchStatus::Pending => "pending",
                    ResearchStatus::Artifact => "artifact",
                    ResearchStatus::Abstained => "abstained",
                    ResearchStatus::Invalidated => "invalidated",
                    ResearchStatus::Expired => "expired",
                    ResearchStatus::Withdrawn => "withdrawn",
                    ResearchStatus::Corrected => "corrected",
                }
            },
            applied_delivery_key: row.applied_delivery_key,
            lifecycle,
            decision,
            provenance: if gap {
                None
            } else {
                view.provenance_bytes().map(<[u8]>::to_vec)
            },
            outcome: if gap {
                None
            } else {
                view.outcome_bytes().map(<[u8]>::to_vec)
            },
        }))
    }
    pub(crate) async fn verified_explanation(
        &self,
        view: View,
    ) -> Result<Option<(String, Vec<u8>)>, Error> {
        let Some(bytes) = view.explanation else {
            return Ok(None);
        };
        let companion = Companion::decode(&bytes).map_err(|e| Error::caused(Kind::Corrupt, e))?;
        let id = companion
            .id()
            .map_err(|e| Error::caused(Kind::Corrupt, e))?;
        let source = edgeagent_contracts::Component::Research.source_uri();
        let proof=sqlx::query!("SELECT envelope,message_type FROM edgeagent_message_inbox WHERE consumer_name='research-projector' AND message_source=$1 AND message_id=$2",source,id).fetch_optional(&self.pool).await?.ok_or_else(||Error::new(Kind::Corrupt))?;
        let envelope = MessageEnvelope::from_json(&proof.envelope)
            .map_err(|e| Error::caused(Kind::Corrupt, e))?;
        let partition = format!("research-request/{}/{}", view.scope, view.request_id);
        let verified = Companion::decode_publication(&envelope)
            .map_err(|e| Error::caused(Kind::Corrupt, e))?;
        if proof.message_type != envelope.message_type()
            || envelope.partition_key() != Some(partition.as_str())
            || envelope.id() != id
            || verified
                .canonical_bytes()
                .map_err(|e| Error::caused(Kind::Corrupt, e))?
                != bytes
        {
            return Err(Error::new(Kind::Corrupt));
        }
        Ok(Some((id, bytes)))
    }
}
