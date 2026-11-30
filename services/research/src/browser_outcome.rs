//! Owner-local Research authorization. The child process is selected by the
//! trusted installation profile and speaks the bounded MarketData protocol.
use crate::{
    loader::{OwnerEndpoint, challenge},
    runtime::{Result, clock_ms},
};
use edgeagent_contracts::browser_outcome_authorization::{
    MAX_PERMIT_BYTES, Permit, Request,
    research::{Grant, MAX_COMMAND_BYTES, Read},
};
use edgeagent_research_postgres::PostgresResearchStore;
use std::{io::Read as _, time::Duration};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

#[derive(Debug)]
enum Refusal {
    Denied,
    Invalid,
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("browser outcome authorization refused")
    }
}

impl std::error::Error for Refusal {}

/// Stable process exit for a failed authorization. Diagnostics carry no input.
pub fn refusal_code(error: &(dyn std::error::Error + 'static)) -> u8 {
    match error.downcast_ref::<Refusal>() {
        Some(Refusal::Denied) => 77,
        Some(Refusal::Invalid) => 65,
        None => 75,
    }
}

pub(crate) async fn execute(mode: &str, scope: &str, store: &PostgresResearchStore) -> Result {
    let mut bytes = Vec::new();
    std::io::stdin()
        .take((MAX_COMMAND_BYTES + 1) as u64)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_COMMAND_BYTES {
        return Err(Refusal::Invalid.into());
    }
    tokio::time::timeout(Duration::from_secs(10), async {
        if mode == "offline-browser-outcome-grant" {
            let grant: Grant = serde_json::from_slice(&bytes).map_err(|_| Refusal::Invalid)?;
            if grant.read.scope != scope {
                return Err(Refusal::Denied.into());
            }
            return Ok(store.set_browser_outcome_grant(&grant).await?);
        }
        let read: Read = serde_json::from_slice(&bytes).map_err(|_| Refusal::Invalid)?;
        read.subject_key().map_err(|_| Refusal::Invalid)?;
        if read.scope != scope
            || read.audience.as_str() != std::env::var("EDGEAGENT_RESEARCH_BROWSER_AUDIENCE")?
            || read.browser_contract.as_str()
                != std::env::var("EDGEAGENT_RESEARCH_BROWSER_CONTRACT")?
        {
            return Err(Refusal::Denied.into());
        }
        authorize(store, &read).await
    })
    .await?
}

async fn authorize(store: &PostgresResearchStore, read: &Read) -> Result {
    let operation = challenge()?;
    let first = store
        .current_browser_outcome(read, &operation)
        .await?
        .ok_or(Refusal::Denied)?;
    let Some(request) = &first.market_request else {
        return Ok(());
    };
    let owner = OwnerEndpoint::from_environment()?;
    let permit = marketdata(&owner, request).await?;
    permit.bind(request, clock_ms()?)?;
    if store
        .current_browser_outcome(read, &operation)
        .await?
        .as_ref()
        != Some(&first)
    {
        return Err(Refusal::Denied.into());
    }
    permit.bind(request, clock_ms()?)?;
    Ok(())
}

async fn marketdata(owner: &OwnerEndpoint, request: &Request) -> Result<Permit> {
    let bytes = request.canonical_bytes()?;
    let mut child = owner
        .command(&request.scope)
        .args([
            "offline-browser-outcome-permit",
            request.acquisition.as_str(),
        ])
        .spawn()?;
    let mut stdin = child.stdin.take().ok_or("owner stdin unavailable")?;
    let stdout = child.stdout.take().ok_or("owner stdout unavailable")?;
    let writing = async {
        let result = stdin.write_all(&bytes).await;
        drop(stdin);
        result
    };
    let reading = async {
        let mut reply = Vec::new();
        stdout
            .take((MAX_PERMIT_BYTES + 1) as u64)
            .read_to_end(&mut reply)
            .await?;
        Ok::<_, std::io::Error>(reply)
    };
    let (written, reply) = tokio::join!(writing, reading);
    let reply = reply?;
    if reply.len() > MAX_PERMIT_BYTES {
        return Err("oversized MarketData permit".into());
    }
    let code = child.wait().await?;
    if code.code() == Some(77) && reply.is_empty() {
        return Err(Refusal::Denied.into());
    }
    written?;
    if !code.success() {
        return Err("MarketData authorization unavailable".into());
    }
    Ok(Permit::decode(&reply)?)
}
