//! Private operator transport for retained synthetic evaluation reports.
use crate::evaluation::{EvaluationStore, ReportLookup, hex};
use serde::Deserialize;
use serde_json::json;
use sqlx::PgPool;
use std::{future::Future, io, path::Path, time::Duration};
use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    net::{UnixListener, UnixStream},
    time::timeout,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    version: u8,
    scope: String,
    plan_digest: String,
}

pub(crate) async fn serve(
    pool: PgPool,
    scope: String,
    path: &Path,
    uid: u32,
    shutdown: impl Future<Output = ()>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let store = EvaluationStore::new(pool, scope.clone())?;
    let listener = UnixListener::from_std(edgeagent_service_runtime::local_socket::bind(path)?)?;
    tokio::pin!(shutdown);
    loop {
        let (mut stream, _) = tokio::select! {
            _ = &mut shutdown => return Ok(()),
            accepted = listener.accept() => accepted?,
        };
        let _ = timeout(
            Duration::from_secs(10),
            respond(&mut stream, &store, &scope, uid),
        )
        .await;
    }
}

async fn respond(
    stream: &mut UnixStream,
    store: &EvaluationStore,
    scope: &str,
    uid: u32,
) -> io::Result<()> {
    let result = if stream
        .peer_cred()
        .is_ok_and(|credentials| credentials.uid() == uid)
    {
        let mut bytes = Vec::new();
        (&mut *stream).take(513).read_to_end(&mut bytes).await?;
        match parse(&bytes, scope) {
            Ok(digest) => match store.report_by_digest(digest).await {
                Ok(ReportLookup::Unknown) => Err("unknown"),
                Ok(ReportLookup::Incomplete) => Err("incomplete"),
                Ok(ReportLookup::Complete(report)) => Ok(report),
                Err(_) => Err("unavailable"),
            },
            Err(status) => Err(status),
        }
    } else {
        Err("denied")
    };
    let header = match &result {
        Ok(report) => json!({
            "version":1, "status":"complete", "evidence":"single_synthetic_path",
            "report_digest":hex(report.digest),
        }),
        Err(status) => json!({"version":1, "status":status}),
    };
    let mut bytes = serde_json::to_vec(&header)?;
    bytes.push(b'\n');
    if let Ok(report) = result {
        bytes.extend(report.bytes);
    }
    stream.write_all(&bytes).await
}

fn parse(bytes: &[u8], scope: &str) -> Result<[u8; 32], &'static str> {
    if bytes.len() > 512 {
        return Err("invalid_request");
    }
    let request: Request = serde_json::from_slice(bytes).map_err(|_| "invalid_request")?;
    if request.version != 1 {
        return Err("invalid_request");
    }
    if request.scope != scope {
        return Err("denied");
    }
    let id = &request.plan_digest;
    if id.len() != 64
        || !id
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
    {
        return Err("invalid_request");
    }
    let mut digest = [0; 32];
    for (index, byte) in digest.iter_mut().enumerate() {
        *byte =
            u8::from_str_radix(&id[2 * index..2 * index + 2], 16).map_err(|_| "invalid_request")?;
    }
    Ok(digest)
}
