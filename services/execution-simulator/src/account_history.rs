//! Local read-only owner transport. The request carries pagination, never authority.
use edgeagent_contracts::audit::AccountAuditFrame;
use edgeagent_simulation_domain::{ArtifactDigest, RetainedRunManifest, risk::RiskAccountId};
use edgeagent_simulation_postgres::AccountHistory;
use serde::{Deserialize, Serialize};
use sqlx::{
    ConnectOptions, PgPool,
    postgres::{PgConnectOptions, PgPoolOptions},
};
use std::{
    env,
    fs::{self, File},
    io::Read as _,
    os::unix::fs::{MetadataExt as _, PermissionsExt as _},
    path::{Path, PathBuf},
    process::ExitCode,
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    net::{UnixListener, UnixStream},
    time::timeout,
};

const REQUEST_BYTES: u64 = 512;
const DEADLINE: Duration = Duration::from_secs(10);

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum HistoryKind {
    Audit,
    Evaluation,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    version: u8,
    kind: HistoryKind,
    after: Option<u64>,
    limit: usize,
    expected_high_water: Option<u64>,
}

#[derive(Serialize)]
struct Record {
    frame: AccountAuditFrame,
    #[serde(skip_serializing_if = "Option::is_none")]
    checkpoint: Option<String>,
}

#[derive(Serialize)]
#[serde(untagged)]
enum Reply {
    Page {
        version: u8,
        owner_revision: u64,
        records: Vec<Record>,
    },
    Refusal {
        error: &'static str,
    },
}

#[tokio::main(flavor = "current_thread")]
pub async fn run() -> ExitCode {
    if env::args_os().len() != 2 {
        eprintln!("usage: edgeagent-execution-simulator serve-account-history");
        return ExitCode::FAILURE;
    }
    if let Err(error) = serve().await {
        eprintln!("account history service failed: {error}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

async fn serve() -> Result<(), &'static str> {
    let path =
        PathBuf::from(env::var_os("EDGEAGENT_ACCOUNT_HISTORY_SOCKET").ok_or("socket required")?);
    let uid: u32 = setting("EDGEAGENT_ACCOUNT_HISTORY_UID")?
        .parse()
        .map_err(|_| "invalid peer UID")?;
    let principal = u128::from_be_bytes(hex_id(&setting("EDGEAGENT_ACCOUNT_HISTORY_PRINCIPAL")?)?);
    let account = RiskAccountId::new(u128::from_be_bytes(hex_id(&setting(
        "EDGEAGENT_ACCOUNT_HISTORY_ACCOUNT",
    )?)?))
    .map_err(|_| "invalid account")?;
    let configuration = ArtifactDigest::from_bytes(hex_id(&setting(
        "EDGEAGENT_ACCOUNT_HISTORY_CONFIGURATION",
    )?)?);
    let path_to_manifest =
        env::var_os("EDGEAGENT_ACCOUNT_HISTORY_MANIFEST").ok_or("manifest required")?;
    let metadata = fs::metadata(&path_to_manifest).map_err(|_| "manifest unavailable")?;
    if !metadata.is_file() {
        return Err("manifest must be a regular file");
    }
    let file = File::open(path_to_manifest).map_err(|_| "manifest unavailable")?;
    let mut bytes = Vec::new();
    file.take(RetainedRunManifest::MAX_ENCODED_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "manifest read failed")?;
    let manifest =
        RetainedRunManifest::from_retained_bytes(&bytes).map_err(|_| "invalid manifest")?;
    let history = AccountHistory::new(account, principal, configuration, &manifest)
        .map_err(|_| "invalid principal")?;

    let schema = setting("EDGEAGENT_SIMULATOR_SCHEMA")?;
    if !schema.starts_with("sim_")
        || schema.len() > 63
        || !schema
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
    {
        return Err("invalid simulator schema");
    }
    let options: PgConnectOptions = setting("EDGEAGENT_POSTGRES_URL")?
        .parse()
        .map_err(|_| "invalid owner database URL")?;
    let options = options
        .options([
            ("search_path", schema.as_str()),
            ("statement_timeout", "3s"),
            ("lock_timeout", "2s"),
            ("default_transaction_read_only", "on"),
        ])
        .disable_statement_logging();
    let pool = PgPoolOptions::new()
        .max_connections(1)
        .acquire_timeout(Duration::from_secs(4))
        .connect_with(options)
        .await
        .map_err(|_| "owner database unavailable")?;
    let listener = bind(&path).map_err(|_| "socket bind failed")?;
    loop {
        let (mut stream, _) = listener
            .accept()
            .await
            .map_err(|_| "socket accept failed")?;
        let _ = timeout(DEADLINE, respond(&mut stream, uid, &history, &pool)).await;
    }
}

fn bind(path: &Path) -> std::io::Result<UnixListener> {
    let parent = path
        .parent()
        .filter(|_| path.is_absolute())
        .ok_or_else(|| std::io::Error::other("absolute socket path required"))?;
    let metadata = fs::symlink_metadata(parent)?;
    // Keep pathname control with the service operator. Peer identity is checked
    // separately even if the socket itself is accessible to other local users.
    if !metadata.is_dir() || metadata.mode() & 0o022 != 0 {
        return Err(std::io::Error::other(
            "socket parent must be a protected directory",
        ));
    }
    let listener = UnixListener::bind(path)?;
    if let Err(error) = fs::set_permissions(path, fs::Permissions::from_mode(0o660)) {
        let _ = fs::remove_file(path);
        return Err(error);
    }
    Ok(listener)
}

async fn respond(
    stream: &mut UnixStream,
    uid: u32,
    history: &AccountHistory<'_>,
    pool: &PgPool,
) -> std::io::Result<()> {
    let result = if stream
        .peer_cred()
        .is_ok_and(|credentials| credentials.uid() == uid)
    {
        let mut request = Vec::new();
        (&mut *stream)
            .take(REQUEST_BYTES + 1)
            .read_to_end(&mut request)
            .await?;
        page(&request, history, pool).await
    } else {
        Err("denied")
    };
    let reply = match result {
        Ok(page) => page,
        Err(error) => Reply::Refusal { error },
    };
    stream.write_all(&serde_json::to_vec(&reply)?).await
}

async fn page(
    bytes: &[u8],
    history: &AccountHistory<'_>,
    pool: &PgPool,
) -> Result<Reply, &'static str> {
    if bytes.len() as u64 > REQUEST_BYTES {
        return Err("invalid_request");
    }
    let request: Request = serde_json::from_slice(bytes).map_err(|_| "invalid_request")?;
    if request.version != 1 || !(1..=8).contains(&request.limit) {
        return Err("invalid_request");
    }
    let mut connection = pool.acquire().await.map_err(|_| "unavailable")?;
    let (owner_revision, records) = match request.kind {
        HistoryKind::Audit => history
            .audit(
                &mut connection,
                request.after,
                request.limit,
                request.expected_high_water,
            )
            .await
            .map(|page| {
                (
                    page.owner_revision,
                    page.frames
                        .into_iter()
                        .map(|frame| Record {
                            frame,
                            checkpoint: None,
                        })
                        .collect(),
                )
            }),
        HistoryKind::Evaluation => history
            .evaluation(
                &mut connection,
                request.after,
                request.limit,
                request.expected_high_water,
            )
            .await
            .map(|page| {
                (
                    page.owner_revision,
                    page.samples
                        .into_iter()
                        .map(|sample| Record {
                            frame: sample.frame,
                            checkpoint: Some(
                                sample
                                    .checkpoint
                                    .iter()
                                    .map(|byte| format!("{byte:02x}"))
                                    .collect(),
                            ),
                        })
                        .collect(),
                )
            }),
    }
    .map_err(|error| match error.code().as_str() {
        "audit_unauthorized" | "audit_scope" => "denied",
        "audit_cursor" | "audit_capacity" => "invalid_request",
        "audit_high_water_changed" => "high_water_changed",
        "audit_history_missing"
        | "evaluation_history_missing"
        | "evaluation_checkpoint_invalid"
        | "admission_invariant" => "history_unavailable",
        _ => "unavailable",
    })?;
    Ok(Reply::Page {
        version: 1,
        owner_revision,
        records,
    })
}

fn hex_id<const N: usize>(text: &str) -> Result<[u8; N], &'static str> {
    let mut id = [0; N];
    if text.len() != N * 2
        || !text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
    {
        return Err("invalid owner identifier");
    }
    for (index, byte) in id.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[index * 2..index * 2 + 2], 16)
            .map_err(|_| "invalid owner identifier")?;
    }
    Ok(id)
}

fn setting(name: &'static str) -> Result<String, &'static str> {
    env::var(name).map_err(|_| name)
}
