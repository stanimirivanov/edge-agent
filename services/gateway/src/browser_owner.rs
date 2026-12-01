//! Bounded invocation of the installed Research browser disclosure authority.
use crate::admission::valid_path_segment;
use edgeagent_contracts::{
    browser_outcome_authorization::research::{MAX_COMMAND_BYTES, Read, Subject},
    evidence::{EvidenceDigest, EvidenceId},
};
use nix::{
    sys::signal::{Signal, killpg},
    unistd::Pid,
};
use std::{path::PathBuf, process::Stdio, time::Duration};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

/// One configured private Research and MarketData installation. Credentials
/// are inherited only by the selected owner process.
pub struct BrowserOwner {
    binary: PathBuf,
    research_database: String,
    research_schema: String,
    market_binary: PathBuf,
    market_root: PathBuf,
    market_database: String,
    scope: String,
    audience: EvidenceId,
    schema: EvidenceDigest,
}

/// Bounded owner refusal with no payload or diagnostics.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OwnerRefusal {
    Denied,
    Unavailable,
}

struct OwnerProcessGroup(Option<Pid>);

impl Drop for OwnerProcessGroup {
    fn drop(&mut self) {
        if let Some(group) = self.0 {
            let _ = killpg(group, Signal::SIGKILL);
        }
    }
}

fn required(
    read: &impl Fn(&str) -> Option<String>,
    name: &'static str,
) -> Result<String, &'static str> {
    read(name).filter(|v| !v.is_empty()).ok_or(name)
}

fn database(value: String) -> Result<String, &'static str> {
    let url = url::Url::parse(&value).map_err(|_| "invalid browser owner database URL")?;
    let loopback = url.host_str().is_some_and(|host| {
        host == "localhost"
            || host
                .trim_matches(['[', ']'])
                .parse::<std::net::IpAddr>()
                .is_ok_and(|ip| ip.is_loopback())
    });
    if !matches!(url.scheme(), "postgres" | "postgresql")
        || !loopback
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err("browser owner database requires loopback without overrides");
    }
    Ok(value)
}

impl BrowserOwner {
    /// Validate the operator-installed binaries, roots and database wiring.
    /// # Errors
    /// Refuses missing or nonlocal configuration without echoing credentials.
    pub fn parse(
        read: &impl Fn(&str) -> Option<String>,
        scope: &str,
        audience: &str,
        schema: &str,
    ) -> Result<Self, &'static str> {
        let binary = PathBuf::from(required(read, "EDGEAGENT_GATEWAY_BROWSER_RESEARCH_BINARY")?);
        let market_binary = PathBuf::from(required(
            read,
            "EDGEAGENT_GATEWAY_BROWSER_MARKET_DATA_BINARY",
        )?);
        let market_root = PathBuf::from(required(
            read,
            "EDGEAGENT_GATEWAY_BROWSER_MARKET_DATA_ROOT",
        )?);
        if [&binary, &market_binary]
            .iter()
            .any(|path| !path.is_absolute() || !path.is_file())
            || !market_root.is_absolute()
            || !market_root.is_dir()
        {
            return Err("browser owner requires installed absolute paths");
        }
        let research_schema = required(read, "EDGEAGENT_GATEWAY_BROWSER_RESEARCH_SCHEMA")?;
        if !valid_path_segment(scope)
            || !research_schema.starts_with("research_")
            || research_schema.len() > 63
            || !research_schema
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        {
            return Err("invalid browser owner scope or Research schema");
        }
        let audience =
            EvidenceId::new(audience).map_err(|_| "invalid browser disclosure audience")?;
        let schema = EvidenceDigest::new(schema).map_err(|_| "invalid browser schema digest")?;
        if schema.as_str().bytes().all(|b| b == b'0') {
            return Err("invalid browser schema digest");
        }
        Ok(Self {
            binary,
            research_database: database(required(
                read,
                "EDGEAGENT_GATEWAY_BROWSER_RESEARCH_DATABASE_URL",
            )?)?,
            research_schema,
            market_binary,
            market_root,
            market_database: database(required(
                read,
                "EDGEAGENT_GATEWAY_BROWSER_MARKET_DATA_DATABASE_URL",
            )?)?,
            scope: scope.into(),
            audience,
            schema,
        })
    }

    /// Check once against the configured Research owner. Success has no bytes
    /// and applies only to the exact subject supplied here.
    /// # Errors
    /// Distinguishes an empty owner denial from unusable authority.
    pub async fn authorize(&self, subject: Subject) -> Result<(), OwnerRefusal> {
        let unavailable = OwnerRefusal::Unavailable;
        tokio::time::timeout(Duration::from_secs(17), async {
            let read = Read {
                scope: self.scope.clone(),
                audience: self.audience.clone(),
                browser_contract: self.schema.clone(),
                subject,
            };
            read.subject_key().map_err(|_| unavailable)?;
            let bytes = serde_json::to_vec(&read).map_err(|_| unavailable)?;
            if bytes.len() > MAX_COMMAND_BYTES {
                return Err(unavailable);
            }
            let mut child = tokio::process::Command::new(&self.binary)
                .arg("offline-browser-outcome-authorize")
                .env_clear()
                .env("EDGEAGENT_POSTGRES_URL", &self.research_database)
                .env("EDGEAGENT_RESEARCH_SCHEMA", &self.research_schema)
                .env("EDGEAGENT_RESEARCH_SCOPE", &self.scope)
                .env(
                    "EDGEAGENT_RESEARCH_BROWSER_AUDIENCE",
                    self.audience.as_str(),
                )
                .env("EDGEAGENT_RESEARCH_BROWSER_CONTRACT", self.schema.as_str())
                .env("EDGEAGENT_RESEARCH_OWNER_BINARY", &self.market_binary)
                .env("EDGEAGENT_RESEARCH_OWNER_ROOT", &self.market_root)
                .env(
                    "EDGEAGENT_RESEARCH_OWNER_DATABASE_URL",
                    &self.market_database,
                )
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .process_group(0)
                .kill_on_drop(true)
                .spawn()
                .map_err(|_| unavailable)?;
            let leader = child
                .id()
                .and_then(|id| i32::try_from(id).ok())
                .filter(|id| *id > 1)
                .ok_or(unavailable)?;
            // Cancel Research and its MarketData descendants before dropping the unreaped child.
            let mut group = OwnerProcessGroup(Some(Pid::from_raw(leader)));
            let mut stdin = child.stdin.take().ok_or(unavailable)?;
            stdin.write_all(&bytes).await.map_err(|_| unavailable)?;
            drop(stdin);
            let mut stdout = child.stdout.take().ok_or(unavailable)?;
            if stdout.read(&mut [0]).await.map_err(|_| unavailable)? != 0 {
                return Err(unavailable);
            }
            let status = child.wait().await.map_err(|_| unavailable)?;
            group.0 = None;
            match status.code() {
                Some(0) => Ok(()),
                Some(77) => Err(OwnerRefusal::Denied),
                _ => Err(unavailable),
            }
        })
        .await
        .unwrap_or(Err(unavailable))
    }
}
