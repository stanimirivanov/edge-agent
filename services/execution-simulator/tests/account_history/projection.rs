use super::{Error, PgConnection, connect, fixture, seed_owner};
use edgeagent_inbox_postgres::PostgresTransactionalMessageHandler as _;
use futures_util::FutureExt as _;
use sqlx::Connection as _;
use std::{panic::AssertUnwindSafe, path::Path, process::Stdio, time::Duration};
use tokio::{process::Command, time::timeout};

#[tokio::test]
#[ignore = "requires the account-history-processes gate and isolated PostgreSQL"]
async fn projector_processes_resume_backfill_and_rebuild_with_duplicate_delivery()
-> Result<(), Error> {
    fixture("projection", exercise).await
}

async fn exercise(
    database: &mut PgConnection,
    url: &str,
    owner_schema: &str,
    owner_role: &str,
    dir: &Path,
) -> Result<(), Error> {
    let (scenario, mut owner, socket, uid) =
        seed_owner(database, url, owner_schema, owner_role, dir).await?;
    let mut owner = owner
        .env("EDGEAGENT_ACCOUNT_HISTORY_UID", uid.to_string())
        .spawn()?;
    drop(connect(&socket, &mut owner).await?);
    let schema = format!("projector_account_{}", std::process::id());
    let rebuild = format!("{schema}_rebuild");
    let role = format!("{schema}_reader");
    let result = AssertUnwindSafe(async {
        sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
            "CREATE ROLE {role} LOGIN PASSWORD 'synthetic-projection-only';
             CREATE SCHEMA {schema}; CREATE SCHEMA {rebuild}"
        ))).execute(&mut *database).await?;
        for schema in [&schema, &rebuild] {
            let mut tx = database.begin().await?;
            sqlx::raw_sql(sqlx::AssertSqlSafe(format!("SET LOCAL search_path TO {schema}")))
                .execute(&mut *tx).await?;
            sqlx::raw_sql(include_str!("../../../audit-projector/migrations/0003_account_projection.sql"))
                .execute(&mut *tx).await?;
            sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
                "GRANT USAGE ON SCHEMA {schema} TO {role};
                 GRANT SELECT, INSERT, UPDATE ON edgeagent_account_views TO {role}"
            ))).execute(&mut *tx).await?;
            tx.commit().await?;
        }
        let reader_url = url.replace(
            "edgeagent:edgeagent-local-postgres@",
            &format!("{role}:synthetic-projection-only@"),
        );
        let context = scenario.context(1)?;
        let mut projector = Command::new(std::env::var_os("EDGEAGENT_PROCESS_PROJECTOR").ok_or("missing built Audit Projector")?);
        projector.arg("offline-account-catch-up")
            .env("EDGEAGENT_POSTGRES_URL", &reader_url)
            .env("EDGEAGENT_PROJECTOR_SCOPE", "synthetic")
            .env("EDGEAGENT_PROJECTOR_ACCOUNT", context.account())
            .env("EDGEAGENT_PROJECTOR_ACCOUNT_SOCKET", &socket)
            .env("EDGEAGENT_PROJECTOR_ACCOUNT_OWNER_UID", uid.to_string())
            .stdout(Stdio::piped())
            .kill_on_drop(true);
        // The same credentials that write the projector view cannot read the owner schema.
        let mut reader = PgConnection::connect(&reader_url).await?;
        let Err(denied) = sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
            "SELECT revision FROM {owner_schema}.simulation_account_audit"
        ))).execute(&mut reader).await else {
            return Err::<(), Error>("projector credentials could read owner history".into());
        };
        assert_eq!(denied.as_database_error().and_then(sqlx::error::DatabaseError::code).as_deref(), Some("42501"));
        reader.close().await?;
        projector.env("EDGEAGENT_PROJECTOR_SCHEMA", &schema);
        let first = timeout(Duration::from_secs(15), projector.output()).await??;
        assert!(first.status.success(), "catch-up did not run");
        assert_eq!(first.stdout, b"1\n");
        let checkpoint = checkpoint(database, &schema).await?;

        projector.env("EDGEAGENT_PROJECTOR_ACCOUNT_OWNER_UID", (uid ^ 1).to_string());
        let foreign = timeout(Duration::from_secs(15), projector.output()).await??;
        assert!(!foreign.status.success());
        assert!(foreign.stdout.is_empty());
        assert_eq!(checkpoint, self::checkpoint(database, &schema).await?);
        projector.env("EDGEAGENT_PROJECTOR_ACCOUNT_OWNER_UID", uid.to_string());

        // Advance the owner while the projector is stopped.
        let mut tx = database.begin().await?;
        context.handle(&mut tx, &scenario.envelope(1, "history-while-projector-stopped")?).await?;
        tx.commit().await?;
        let record: (Vec<u8>, Option<Vec<u8>>, Option<Vec<u8>>) = sqlx::query_as("DELETE FROM simulation_account_audit WHERE revision=2 RETURNING payload,evaluation_checkpoint,evaluation_binding")
            .fetch_one(&mut *database).await?;
        let failed = timeout(Duration::from_secs(15), projector.output()).await??;
        assert!(!failed.status.success());
        assert!(failed.stdout.is_empty());
        assert_eq!(checkpoint, self::checkpoint(database, &schema).await?);
        // Only this fixture edits the source archive to exercise a missing revision.
        sqlx::query("INSERT INTO simulation_account_audit (account,revision,payload,evaluation_checkpoint,evaluation_binding) VALUES ($1,2,$2,$3,$4)")
            .bind(context.account()).bind(record.0).bind(record.1).bind(record.2).execute(&mut *database).await?;

        // Block both projector writes after both processes fetch the same owner page.
        let mut lock = database.begin().await?;
        sqlx::raw_sql(sqlx::AssertSqlSafe(format!("SELECT revision FROM {schema}.edgeagent_account_views FOR UPDATE")))
            .execute(&mut *lock).await?;
        let left = projector.spawn()?;
        let right = projector.spawn()?;
        timeout(Duration::from_secs(4), async {
            loop {
                sqlx::query("SELECT pg_stat_clear_snapshot()").execute(&mut *lock).await?;
                let waiting: i64 = sqlx::query_scalar(
                    "SELECT count(*) FROM pg_stat_activity WHERE usename=$1 AND wait_event_type='Lock'"
                ).bind(&role).fetch_one(&mut *lock).await?;
                if waiting == 2 {
                    return Ok::<_, sqlx::Error>(());
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }).await??;
        lock.commit().await?;
        for child in [left, right] {
            let output = timeout(Duration::from_secs(15), child.wait_with_output()).await??;
            assert!(output.status.success());
            assert_eq!(output.stdout, b"2\n");
        }
        let resumed = self::checkpoint(database, &schema).await?;
        assert_eq!(resumed.0, 2);
        projector.env("EDGEAGENT_PROJECTOR_SCHEMA", &rebuild);
        let rebuilt = timeout(Duration::from_secs(15), projector.output()).await??;
        assert!(rebuilt.status.success());
        assert_eq!(resumed, self::checkpoint(database, &rebuild).await?);
        Ok(())
    }).catch_unwind().await;
    owner.kill().await?;
    let cleanup = sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "DROP SCHEMA IF EXISTS {schema} CASCADE; DROP SCHEMA IF EXISTS {rebuild} CASCADE; DROP ROLE IF EXISTS {role}"
    ))).execute(database).await;
    match result {
        Ok(result) => result?,
        Err(panic) => std::panic::resume_unwind(panic),
    }
    cleanup?;
    Ok(())
}

async fn checkpoint(database: &mut PgConnection, schema: &str) -> Result<(i64, Vec<u8>), Error> {
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT revision, checkpoint FROM {schema}.edgeagent_account_views WHERE caller_scope='synthetic'"
    ))).fetch_one(database).await?)
}
