//! Evaluation continuations retained with their exact account audit revisions.
use super::{authorized_revision, decode_frame};
use crate::{AdmissionContext, permanent, signed, storage, unsigned};
use edgeagent_contracts::audit::AccountAuditFrame;
use edgeagent_messaging::HandlerFailure;
use edgeagent_simulation_domain::{ArtifactDigest, Run};
use sqlx::PgConnection;

/// One owner-retained account audit revision and its same-commit continuation.
pub struct EvaluationRecord {
    /// Immutable account audit frame, unchanged from the audit export.
    pub frame: AccountAuditFrame,
    /// Retained P05 continuation validated against the original run manifest.
    pub checkpoint: Vec<u8>,
}

/// Bounded contiguous evaluation records at an observed owner revision.
pub struct EvaluationPage {
    /// Records after the exclusive revision cursor, at most eight per page.
    pub samples: Vec<EvaluationRecord>,
    /// Authoritative revision observed before reading the immutable records.
    pub owner_revision: u64,
}

/// Read a bounded evaluation page inside the owner adapter. Composition must
/// supply the original run/configuration and an already verified principal.
/// Start at genesis and accept a trace only after reaching its expected final
/// revision, with an unchanged high-water across all pages.
///
/// # Errors
/// Refuses unauthorized, missing, malformed or mismatched history and invalid
/// cursors or limits. Legacy audit frames without continuations cannot be used.
pub async fn export_evaluation_trace(
    connection: &mut PgConnection,
    context: &AdmissionContext<'_>,
    after: Option<u64>,
    limit: usize,
) -> Result<EvaluationPage, HandlerFailure> {
    if !(1..=8).contains(&limit) {
        return Err(permanent("audit_capacity"));
    }
    let revision = authorized_revision(connection, context, after).await?;
    let water = unsigned(revision)?;
    let cursor = after.map(signed).transpose()?.unwrap_or(-1);
    let first_revision = after.map_or(0, |n| n + 1);
    let expected_len = (water + 1 - first_revision).min(limit as u64);
    let limit = signed(limit as u64)?;
    let rows = sqlx::query!(
        "SELECT revision, payload, evaluation_checkpoint, evaluation_binding
         FROM simulation_account_audit
         WHERE account = $1 AND revision > $2 AND revision <= $3
         ORDER BY revision LIMIT $4",
        context.account(),
        cursor,
        revision,
        limit
    )
    .fetch_all(connection)
    .await
    .map_err(storage)?;
    if rows.len() as u64 != expected_len {
        return Err(permanent("evaluation_history_missing"));
    }
    let mut samples = Vec::with_capacity(rows.len());
    for (expected, row) in (first_revision..).zip(rows) {
        let frame = decode_frame(context, expected, row.revision, &row.payload)?;
        let checkpoint = row
            .evaluation_checkpoint
            .ok_or_else(|| permanent("evaluation_history_missing"))?;
        let binding = checkpoint_binding(&row.payload, &checkpoint);
        if row.evaluation_binding.as_deref() != Some(binding.as_slice())
            || Run::restore(context.manifest, &checkpoint).is_err()
        {
            return Err(permanent("evaluation_checkpoint_invalid"));
        }
        samples.push(EvaluationRecord { frame, checkpoint });
    }
    Ok(EvaluationPage {
        samples,
        owner_revision: water,
    })
}

pub(super) fn checkpoint_binding(payload: &[u8], checkpoint: &[u8]) -> [u8; 32] {
    // The audit bytes include account, configuration, manifest and revision.
    // The digest detects a mismatched pair. Authorization belongs to the owner.
    let mut bound = b"EA-EVALUATION-CHECKPOINT1\0".to_vec();
    bound.extend((payload.len() as u64).to_be_bytes());
    bound.extend(payload);
    bound.extend(checkpoint);
    ArtifactDigest::of(&bound).bytes()
}
