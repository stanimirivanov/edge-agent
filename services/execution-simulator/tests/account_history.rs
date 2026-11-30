//! Exercise the packaged service command with invented owner history and PostgreSQL.
use edgeagent_event_spine_conformance::accounts::{Error, Scenario};
use edgeagent_inbox_postgres::PostgresTransactionalMessageHandler;
use edgeagent_outbox_postgres::PostgresOutbox;
use futures_util::FutureExt as _;
use sqlx::{Connection, PgConnection};
use std::{
    os::unix::fs::{DirBuilderExt as _, MetadataExt as _},
    panic::AssertUnwindSafe,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::UnixStream,
    process::{Child, Command},
    time::timeout,
};

#[path = "account_history/projection.rs"]
mod projection;

#[tokio::test]
#[ignore = "requires isolated EDGEAGENT_POSTGRES_URL"]
async fn socket_rechecks_the_owner_grant_between_pages() -> Result<(), Error> {
    fixture("history", exercise).await
}

async fn fixture(
    label: &str,
    run: impl AsyncFnOnce(&mut PgConnection, &str, &str, &str, &Path) -> Result<(), Error>,
) -> Result<(), Error> {
    let url = std::env::var("EDGEAGENT_POSTGRES_URL")?;
    if url != "postgresql://edgeagent:edgeagent-local-postgres@127.0.0.1:5432/edgeagent" {
        return Err("account history proof requires the disposable loopback fixture".into());
    }
    let mut database = PgConnection::connect(&url).await?;
    let schema = format!("sim_{label}_{}", std::process::id());
    let role = format!("{schema}_reader");
    let dir = std::env::temp_dir().join(&schema);
    std::fs::DirBuilder::new().mode(0o700).create(&dir)?;
    let result = AssertUnwindSafe(run(&mut database, &url, &schema, &role, &dir))
        .catch_unwind()
        .await;
    let cleanup = sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "DROP SCHEMA IF EXISTS {schema} CASCADE; DROP ROLE IF EXISTS {role}"
    )))
    .execute(&mut database)
    .await;
    let files = std::fs::remove_dir_all(dir);
    match result {
        Ok(result) => result?,
        Err(panic) => std::panic::resume_unwind(panic),
    }
    cleanup?;
    files?;
    Ok(())
}

async fn seed_owner(
    database: &mut PgConnection,
    url: &str,
    schema: &str,
    role: &str,
    dir: &Path,
) -> Result<(Scenario, Command, PathBuf, u32), Error> {
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "CREATE SCHEMA {schema}; SET search_path TO {schema}"
    )))
    .execute(&mut *database)
    .await?;
    for migration in PostgresOutbox::MIGRATIONS
        .into_iter()
        .chain([edgeagent_simulation_postgres::MIGRATION_SQL])
    {
        sqlx::raw_sql(migration).execute(&mut *database).await?;
    }
    let scenario = Scenario::new("cash")?;
    let context = scenario.context(1)?;
    edgeagent_simulation_postgres::provision(
        database,
        &context,
        scenario.funding(),
        &scenario.valuations()?,
        &scenario.inventory()?,
    )
    .await?;
    let envelope = scenario.envelope(0, "history-socket-seed")?;
    let mut transaction = database.begin().await?;
    context.handle(&mut transaction, &envelope).await?;
    transaction.commit().await?;
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "CREATE ROLE {role} LOGIN PASSWORD 'synthetic-history-only';
         GRANT USAGE ON SCHEMA {schema} TO {role};
         GRANT SELECT ON simulation_account, simulation_account_grant, simulation_account_audit TO {role}"
    ))).execute(&mut *database).await?;
    let reader_url = url.replace(
        "edgeagent:edgeagent-local-postgres@",
        &format!("{role}:synthetic-history-only@"),
    );
    if reader_url == url {
        return Err("expected disposable loopback fixture".into());
    }
    let manifest = dir.join("manifest");
    std::fs::write(&manifest, scenario.run_manifest().canonical_bytes())?;
    let configuration: String = context
        .configuration()
        .bytes()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let socket = dir.join("history.sock");
    let uid = std::fs::metadata(dir)?.uid();
    let mut command = Command::new(env!("CARGO_BIN_EXE_edgeagent-execution-simulator"));
    command
        .arg("serve-account-history")
        .env("EDGEAGENT_POSTGRES_URL", reader_url)
        .env("EDGEAGENT_SIMULATOR_SCHEMA", schema)
        .env("EDGEAGENT_ACCOUNT_HISTORY_SOCKET", &socket)
        .env("EDGEAGENT_ACCOUNT_HISTORY_PRINCIPAL", format!("{:032x}", 1))
        .env("EDGEAGENT_ACCOUNT_HISTORY_ACCOUNT", context.account())
        .env("EDGEAGENT_ACCOUNT_HISTORY_CONFIGURATION", configuration)
        .env("EDGEAGENT_ACCOUNT_HISTORY_MANIFEST", manifest)
        .stdout(Stdio::null())
        .kill_on_drop(true);
    Ok((scenario, command, socket, uid))
}

async fn exercise(
    database: &mut PgConnection,
    url: &str,
    schema: &str,
    role: &str,
    dir: &Path,
) -> Result<(), Error> {
    let (scenario, mut command, socket, uid) = seed_owner(database, url, schema, role, dir).await?;
    let context = scenario.context(1)?;
    let mut refused = command
        .env("EDGEAGENT_ACCOUNT_HISTORY_UID", (uid ^ 1).to_string())
        .spawn()?;
    let mut peer = connect(&socket, &mut refused).await?;
    let wrong_uid = read_reply(&mut peer).await?;
    refused.kill().await?;
    std::fs::remove_file(&socket)?;
    assert_eq!(wrong_uid, serde_json::json!({"error":"denied"}));
    let mut child = command
        .env("EDGEAGENT_ACCOUNT_HISTORY_UID", uid.to_string())
        .spawn()?;
    let result = async {
        let mut stream = connect(&socket, &mut child).await?;
        let first = request(&mut stream, br#"{"version":1,"kind":"audit","limit":1}"#).await?;
        assert_eq!(first["owner_revision"], 1);
        let owner_page =
            edgeagent_simulation_postgres::export_audit(database, &context, None, 1).await?;
        assert_eq!(
            first["records"][0]["frame"],
            serde_json::to_value(&owner_page.frames[0])?
        );
        let evaluation = request(&mut UnixStream::connect(&socket).await?,
            br#"{"version":1,"kind":"evaluation","after":0,"limit":1,"expected_high_water":1}"#,
        ).await?;
        let retained = edgeagent_simulation_postgres::export_evaluation_trace(database, &context, Some(0), 1).await?;
        let checkpoint: String = retained.samples[0].checkpoint.iter().map(|byte| format!("{byte:02x}")).collect();
        assert_eq!(evaluation["records"][0]["checkpoint"], checkpoint);
        assert_eq!(evaluation["records"][0]["frame"], serde_json::to_value(&retained.samples[0].frame)?);
        for (query, code) in [
            (br#"{"version":1,"kind":"audit","after":0,"limit":1,"expected_high_water":0}"#.as_slice(), "high_water_changed"),
            (br#"{"version":1,"kind":"audit","limit":1,"principal":"1"}"#.as_slice(), "invalid_request"),
            (br#"{"version":1,"kind":"audit","limit":9}"#.as_slice(), "invalid_request"),
        ] {
            let reply = request(&mut UnixStream::connect(&socket).await?, query).await?;
            assert_eq!(reply, serde_json::json!({"error":code}));
        }

        // Copy the legacy column shape into the migrated archive.
        sqlx::query("UPDATE simulation_account_audit SET evaluation_checkpoint=NULL,evaluation_binding=NULL WHERE revision=1")
            .execute(&mut *database).await?;
        let legacy_audit = request(&mut UnixStream::connect(&socket).await?,
            br#"{"version":1,"kind":"audit","after":0,"limit":1,"expected_high_water":1}"#,
        ).await?;
        assert_eq!(legacy_audit["records"][0]["frame"], evaluation["records"][0]["frame"]);
        let legacy_eval = request(&mut UnixStream::connect(&socket).await?,
            br#"{"version":1,"kind":"evaluation","after":0,"limit":1,"expected_high_water":1}"#,
        ).await?;
        assert_eq!(legacy_eval, serde_json::json!({"error":"history_unavailable"}));

        // Parsed JSON can be equivalent while the exact retained bytes differ.
        sqlx::query("UPDATE simulation_account_audit SET payload=payload || decode('20','hex') WHERE revision=1")
            .execute(&mut *database).await?;
        let corrupted = request(&mut UnixStream::connect(&socket).await?,
            br#"{"version":1,"kind":"audit","limit":2}"#,
        ).await?;
        assert_eq!(corrupted, serde_json::json!({"error":"history_unavailable"}));
        sqlx::query("DELETE FROM simulation_account_grant")
            .execute(database)
            .await?;
        let mut stream = UnixStream::connect(&socket).await?;
        let denied = request(
            &mut stream,
            br#"{"version":1,"kind":"audit","after":0,"limit":1,"expected_high_water":1}"#,
        )
        .await?;
        assert_eq!(denied, serde_json::json!({"error":"denied"}));
        Ok(())
    }
    .await;
    child.kill().await?;
    result
}

async fn connect(socket: &Path, child: &mut Child) -> Result<UnixStream, Error> {
    let stream = timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(stream) = UnixStream::connect(socket).await {
                break Ok(stream);
            }
            if let Some(status) = child.try_wait()? {
                break Err(std::io::Error::other(format!("owner exited {status}")));
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await??;
    Ok(stream)
}

async fn request(stream: &mut UnixStream, body: &[u8]) -> Result<serde_json::Value, Error> {
    timeout(Duration::from_secs(5), async {
        stream.write_all(body).await?;
        stream.shutdown().await?;
        read_reply(stream).await
    })
    .await?
}

async fn read_reply(stream: &mut UnixStream) -> Result<serde_json::Value, Error> {
    let mut response = Vec::new();
    timeout(
        Duration::from_secs(5),
        stream.take(9 * 1024 * 1024).read_to_end(&mut response),
    )
    .await??;
    Ok(serde_json::from_slice(&response)?)
}
