//! Browser-safe response fields bound to the exact subject Research must authorize.
use super::{
    Error, Observation, ProjectorClient, ReadKind, View, cause, decode_outcome, unavailable,
    valid_path_segment,
};
use axum::http::StatusCode;
use edgeagent_contracts::{
    browser_outcome_authorization::research::Subject,
    evidence::EvidenceDigest,
    research::{AbstentionReason, ResearchArtifact, ResearchRecord},
};
use serde_json::{Value, json};
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_SAFE_INTEGER: i64 = 9_007_199_254_740_991;

pub(crate) struct BrowserOutcome {
    pub(crate) status: StatusCode,
    pub(crate) body: Value,
    pub(crate) subject: Subject,
    expires_at_ms: Option<i64>,
}

impl BrowserOutcome {
    pub(crate) fn ensure_fresh(&self) -> Result<(), Error> {
        if let Some(expires_at_ms) = self.expires_at_ms {
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(cause)?;
            let now_ms = i64::try_from(now.as_millis()).map_err(cause)?;
            if now_ms >= expires_at_ms {
                return Err(unavailable());
            }
        }
        Ok(())
    }
}

impl ProjectorClient {
    pub(crate) async fn browser_outcome(
        &self,
        scope: &str,
        id: &str,
    ) -> Result<BrowserOutcome, Error> {
        if !valid_path_segment(scope) || !valid_path_segment(id) {
            return Err(unavailable());
        }
        let _permit = self.slots.try_acquire().map_err(cause)?;
        let (status, bytes) = self.fetch(scope, id, ReadKind::Outcome).await?;
        if status == StatusCode::OK {
            return terminal(id, decode_outcome(&bytes, scope, id)?);
        }
        let observed = Observation::decode(&bytes, status, ReadKind::Outcome)?;
        if status == StatusCode::GONE {
            return self.closed_outcome(scope, id, &observed.status).await;
        }
        Ok(BrowserOutcome {
            status,
            body: json!({"status":observed.status}),
            subject: Subject::Observation,
            expires_at_ms: None,
        })
    }

    async fn closed_outcome(
        &self,
        scope: &str,
        id: &str,
        observed: &str,
    ) -> Result<BrowserOutcome, Error> {
        let (status, bytes) = self.fetch(scope, id, ReadKind::Status).await?;
        if status != StatusCode::OK {
            return Err(unavailable());
        }
        let view = View::decode(&bytes, scope, id)?;
        let lifecycle = view
            .lifecycle
            .filter(|_| view.status == observed)
            .ok_or_else(unavailable)?;
        let effective_at_ms = checked_millis(lifecycle.effective_at_ms)?;
        let digest = record_digest(&ResearchRecord::Lifecycle(lifecycle))?;
        Ok(BrowserOutcome {
            status: StatusCode::GONE,
            body: json!({
                "status": observed,
                "request_id": id,
                "effective_at_ms": effective_at_ms,
            }),
            subject: Subject::Lifecycle {
                request_id: id.into(),
                digest,
            },
            expires_at_ms: None,
        })
    }
}

fn terminal(id: &str, record: ResearchRecord) -> Result<BrowserOutcome, Error> {
    let digest = record_digest(&record)?;
    match record {
        ResearchRecord::Artifact(artifact) => published(id, digest, artifact),
        ResearchRecord::Abstention(abstention) => Ok(BrowserOutcome {
            status: StatusCode::OK,
            body: json!({
                "status": "abstained",
                "request_id": id,
                "decision_at_ms": checked_millis(abstention.request.decision_at_ms)?,
                "reason": match abstention.reason {
                    AbstentionReason::InsufficientHistory => "insufficient_history",
                    AbstentionReason::FutureEvidence => "future_evidence",
                    AbstentionReason::StaleEvidence => "stale_evidence",
                    AbstentionReason::InvalidEvidence => "invalid_evidence",
                    AbstentionReason::UnsupportedUniverse => "unsupported_universe",
                    AbstentionReason::MissingEntitlement => "missing_entitlement",
                    AbstentionReason::NoEligibleCandidate => "no_eligible_candidate",
                },
            }),
            subject: Subject::Abstention {
                request_id: id.into(),
                digest,
            },
            expires_at_ms: None,
        }),
        _ => Err(unavailable()),
    }
}

fn published(
    id: &str,
    digest: EvidenceDigest,
    artifact: ResearchArtifact,
) -> Result<BrowserOutcome, Error> {
    let decision_at_ms = checked_millis(artifact.request.decision_at_ms)?;
    let expires_at_ms = checked_millis(artifact.expires_at_ms)?;
    let ranking = artifact
        .ranking
        .into_iter()
        .map(|candidate| {
            if !(-MAX_SAFE_INTEGER..=MAX_SAFE_INTEGER).contains(&candidate.score_ppm) {
                return Err(unavailable());
            }
            Ok(json!({"instrument":candidate.instrument,"score_ppm":candidate.score_ppm}))
        })
        .collect::<Result<Vec<_>, Error>>()?;
    let evidence = artifact
        .evidence
        .into_iter()
        .map(|reference| {
            Ok(json!({
                "instrument": reference.instrument,
                "digest": reference.digest,
                "available_at_ms": checked_millis(reference.available_at_ms)?,
            }))
        })
        .collect::<Result<Vec<_>, Error>>()?;
    let result = BrowserOutcome {
        status: StatusCode::OK,
        body: json!({
            "status": "artifact",
            "request_id": id,
            "artifact_digest": digest.as_str(),
            "decision_at_ms": decision_at_ms,
            "expires_at_ms": expires_at_ms,
            "ranking": ranking,
            "evidence": evidence,
        }),
        subject: Subject::Artifact {
            request_id: id.into(),
            digest,
        },
        expires_at_ms: Some(expires_at_ms),
    };
    result.ensure_fresh()?;
    Ok(result)
}

fn checked_millis(value: i64) -> Result<i64, Error> {
    (0..=MAX_SAFE_INTEGER)
        .contains(&value)
        .then_some(value)
        .ok_or_else(unavailable)
}

fn record_digest(record: &ResearchRecord) -> Result<EvidenceDigest, Error> {
    EvidenceDigest::new(&record.digest().map_err(cause)?).map_err(cause)
}

#[cfg(test)]
mod tests;
