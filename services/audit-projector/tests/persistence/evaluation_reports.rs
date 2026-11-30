use super::{Database, Result};
use futures_util::FutureExt as _;
use std::{
    os::unix::fs::{DirBuilderExt as _, MetadataExt as _},
    panic::AssertUnwindSafe,
    path::Path,
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    net::UnixStream,
    process::{Child, Command},
    time::timeout,
};

#[tokio::test]
#[ignore = "requires isolated PostgreSQL via EDGEAGENT_POSTGRES_URL"]
async fn operator_reads_exact_report_by_scoped_plan_digest() -> Result {
    let url = std::env::var("EDGEAGENT_POSTGRES_URL")?;
    if url != "postgresql://edgeagent:edgeagent-local-postgres@127.0.0.1:5432/edgeagent" {
        return Err("report proof requires the disposable loopback fixture".into());
    }
    let db = Database::new().await?;
    let role = format!("{}_reports", db.schema);
    let reader_url = url.replace(
        "edgeagent:edgeagent-local-postgres@",
        &format!("{role}:synthetic-evaluation-only@"),
    );
    let directory = std::env::temp_dir().join(format!("evaluation_{}", db.key));
    std::fs::DirBuilder::new().mode(0o700).create(&directory)?;
    let result = AssertUnwindSafe(async {
        sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
            "CREATE ROLE {role} LOGIN PASSWORD 'synthetic-evaluation-only';
             GRANT USAGE ON SCHEMA {} TO {role};
             GRANT SELECT ON edgeagent_evaluation_plans,edgeagent_evaluation_reports TO {role}",
            db.schema,
        )))
        .execute(&db.pool)
        .await?;
        exercise(&db, &directory, &reader_url, &role).await
    })
    .catch_unwind()
    .await;
    let cleanup = sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "DROP OWNED BY {role}; DROP ROLE {role}"
    )))
    .execute(&db.pool)
    .await;
    let files = std::fs::remove_dir_all(directory);
    db.finish(result).await?;
    cleanup?;
    files?;
    Ok(())
}

async fn exercise(db: &Database, directory: &Path, reader_url: &str, role: &str) -> Result {
    let plan = register(db, "offline", b"invented frozen plan").await?;
    let report = report_fixture(&plan);
    let digest = retain(db, &plan, &report).await?;
    let pending = register(db, "offline", b"registered but incomplete").await?;
    let foreign = register(db, "elsewhere", b"other scope plan").await?;
    let corrupt = register(db, "offline", b"plan with misbound report").await?;
    retain(db, &corrupt, &report).await?;
    let socket = directory.join("read.sock");
    let uid = std::fs::metadata(directory)?.uid();
    let mut command = Command::from(db.command("serve-evaluation-reports"));
    command
        .env("EDGEAGENT_POSTGRES_URL", reader_url)
        .env("EDGEAGENT_PROJECTOR_EVALUATION_SOCKET", &socket)
        .kill_on_drop(true);
    let mut refused = command
        .env(
            "EDGEAGENT_PROJECTOR_EVALUATION_OPERATOR_UID",
            (uid ^ 1).to_string(),
        )
        .spawn()?;
    let mut peer = connect(&socket, &mut refused).await?;
    assert_status(&receive(&mut peer).await?, "denied")?;
    refused.kill().await?;
    std::fs::remove_file(&socket)?;
    let mut child = command
        .env(
            "EDGEAGENT_PROJECTOR_EVALUATION_OPERATOR_UID",
            uid.to_string(),
        )
        .spawn()?;
    let mut peer = connect(&socket, &mut child).await?;
    let bytes = request(&mut peer, "offline", &plan).await?;
    let split = bytes
        .iter()
        .position(|byte| *byte == b'\n')
        .ok_or("missing response delimiter")?;
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&bytes[..split])?,
        serde_json::json!({"version":1,"status":"complete","report_digest":digest,"evidence":"single_synthetic_path"})
    );
    assert_eq!(&bytes[split + 1..], report);
    for (scope, plan, expected) in [
        ("offline", pending.as_str(), "incomplete"),
        ("offline", foreign.as_str(), "unknown"),
        ("elsewhere", foreign.as_str(), "denied"),
        ("offline", corrupt.as_str(), "unavailable"),
        ("offline", "not-a-digest", "invalid_request"),
    ] {
        let mut stream = UnixStream::connect(&socket).await?;
        assert_status(&request(&mut stream, scope, plan).await?, expected)?;
    }
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "REVOKE SELECT ON edgeagent_evaluation_reports FROM {role}"
    )))
    .execute(&db.pool)
    .await?;
    let mut stream = UnixStream::connect(&socket).await?;
    assert_status(
        &request(&mut stream, "offline", &plan).await?,
        "unavailable",
    )?;
    child.kill().await?;
    Ok(())
}

fn assert_status(bytes: &[u8], status: &str) -> Result {
    let header = bytes
        .strip_suffix(b"\n")
        .ok_or("missing response delimiter")?;
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(header)?,
        serde_json::json!({"version":1,"status":status})
    );
    Ok(())
}

async fn register(db: &Database, scope: &str, bytes: &[u8]) -> Result<String> {
    Ok(sqlx::query_scalar(
        "INSERT INTO edgeagent_evaluation_plans(caller_scope,plan_digest,plan)
         VALUES($1,sha256($2),$2) RETURNING encode(plan_digest,'hex')",
    )
    .bind(scope)
    .bind(bytes)
    .fetch_one(&db.pool)
    .await?)
}

async fn retain(db: &Database, plan: &str, report: &[u8]) -> Result<String> {
    Ok(sqlx::query_scalar(
        "INSERT INTO edgeagent_evaluation_reports(caller_scope,plan_digest,report,report_digest)
         VALUES('offline',decode($1,'hex'),$2,sha256($2)) RETURNING encode(report_digest,'hex')",
    )
    .bind(plan)
    .bind(report)
    .fetch_one(&db.pool)
    .await?)
}

fn report_fixture(plan: &str) -> Vec<u8> {
    let cases = ["baseline", "cost", "latency", "liquidity"].map(|axis| {
        format!(concat!(
            r#"{{"axis":"{}","profile":"{}","trace":"{}","transitions":2,"orders":1,"filled_units":[1,0],"#,
            r#""fees_cents":0,"net_cents":0,"gross_cash_flow_cents":2,"book_drawdown_cents":0,"risk_breached":false,"#,
            r#""net_delta_cents":0,"fee_delta_cents":0}}"#
        ), axis, "a".repeat(64), "b".repeat(64))
    });
    format!(
        concat!(
            r#"{{"version":"edgeagent.frozen-evaluation.v1","plan":"{0}","paths_per_case":1,"#,
            r#""uncertainty":"not_estimated_single_synthetic_path","cases":[{1}]}}"#
        ),
        plan,
        cases.join(",")
    )
    .into_bytes()
}

async fn connect(socket: &Path, child: &mut Child) -> Result<UnixStream> {
    timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(stream) = UnixStream::connect(socket).await {
                return Ok(stream);
            }
            if let Some(status) = child.try_wait()? {
                return Err(format!("report reader exited {status}").into());
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await?
}

async fn request(peer: &mut UnixStream, scope: &str, plan: &str) -> Result<Vec<u8>> {
    let request =
        serde_json::to_vec(&serde_json::json!({"version":1,"scope":scope,"plan_digest":plan}))?;
    peer.write_all(&request).await?;
    peer.shutdown().await?;
    receive(peer).await
}

async fn receive(peer: &mut UnixStream) -> Result<Vec<u8>> {
    let mut reply = Vec::new();
    timeout(
        Duration::from_secs(5),
        peer.take(66_000).read_to_end(&mut reply),
    )
    .await??;
    Ok(reply)
}
