//! Owner-local browser outcome review and fresh authorization.
use super::*;
use edgeagent_contracts::browser_outcome_authorization::{MAX_REQUEST_BYTES, Request};
use edgeagent_market_data_postgres::{BrowserOutcomeReview, PostgresResearchEvidence};
use std::io::{Read as _, Write as _};

pub(super) async fn execute(
    config: &config::Config,
    bridge: &PostgresResearchEvidence,
    ledger: &PostgresAcquisitionLedger,
    storage: &impl EvidenceStorage,
) -> Result {
    let acquisition = EvidenceId::new(&format!(
        "{:032x}",
        config.request.ok_or("missing acquisition")?
    ))?;
    let is_review = config.command == "offline-browser-outcome-review";
    let limit = if is_review {
        BrowserOutcomeReview::MAX_BYTES
    } else {
        MAX_REQUEST_BYTES
    };
    let mut bytes = Vec::new();
    std::io::stdin()
        .take((limit + 1) as u64)
        .read_to_end(&mut bytes)?;
    if is_review {
        let review = BrowserOutcomeReview::decode(&bytes)?;
        bridge.review_browser_outcome(&acquisition, &review).await?;
        return Ok(());
    }

    let request = Request::decode(&bytes)?;
    if request.acquisition != acquisition
        || request.scope != std::env::var("EDGEAGENT_OFFLINE_RESEARCH_SCOPE")?
    {
        return Err(BudgetError::new(BudgetErrorKind::Denied).into());
    }
    let (admission, object) = bridge.browser_outcome_evidence(&request).await?;
    let job = Job::restore(&admission)?;
    let access = Access {
        job: &job,
        captured: now()?,
    };
    RetainedEvidenceStorage::new(storage, ledger)
        .get(&object, &access)
        .await?;
    let permit = bridge.browser_outcome_permit(&request, &access).await?;
    std::io::stdout().write_all(&permit.canonical_bytes()?)?;
    Ok(())
}
