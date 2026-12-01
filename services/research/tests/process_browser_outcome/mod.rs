use super::*;
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt as _;

const AUDIENCE: &str = "00000000000000000000000000000002";
const ACQUISITION: &str = "00000000000000000000000000000001";
const SCHEMA: &str = "834a3eb812d0f631b9a8503a27d34f7268d06e83fd2f6b070adcbd1f61c514f0";

fn read(subject: Value) -> Value {
    json!({"scope":"operator","audience":AUDIENCE,"browser_contract":SCHEMA,"subject":subject})
}

async fn authorize(h: &Journey, read: &Value) -> Result<i32> {
    let input = serde_json::to_vec(read)?;
    let mut child = h
        .command("research", "offline-browser-outcome-authorize")?
        .env("EDGEAGENT_RESEARCH_BROWSER_AUDIENCE", AUDIENCE)
        .env("EDGEAGENT_RESEARCH_BROWSER_CONTRACT", SCHEMA)
        .stdin(std::process::Stdio::piped())
        .spawn()?;
    let mut stdin = child.stdin.take().ok_or("missing Research stdin")?;
    let written = stdin.write_all(&input).await;
    drop(stdin);
    let result = tokio::time::timeout(Duration::from_secs(12), child.wait_with_output()).await??;
    if let Err(error) = written
        && error.kind() != std::io::ErrorKind::BrokenPipe
    {
        return Err(error.into());
    }
    assert!(result.stdout.is_empty());
    Ok(result.status.code().ok_or("unexpected signal")?)
}

async fn grant(h: &Journey, read: &Value, revision: i64, revoked: bool) -> Result {
    let bytes = serde_json::to_vec(&json!({
        "read":read,"revision":revision,"revoked":revoked,
        "valid_from_ms":0,"expires_at_ms":9_007_199_254_740_991_i64,
    }))?;
    assert!(
        h.input("research", "offline-browser-outcome-grant", &bytes)
            .await?
            .is_empty()
    );
    Ok(())
}

async fn committed_outcome(h: &mut Journey, lookback: u16) -> Result<ResearchRecord> {
    h.seed_history().await?;
    h.start_servers().await?;
    submit(h, lookback).await?;
    h.run("research", "offline-worker", &[]).await?;
    let bytes: Vec<u8> = sqlx::query_scalar("SELECT outcome FROM edgeagent_research_completions")
        .fetch_one(&h.research.pool)
        .await?;
    Ok(ResearchRecord::decode(&bytes)?)
}

async fn revoke_during_owner_check(h: &Journey, query: &Value) -> Result {
    let scope: String = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT rights_scope FROM {}.edgeagent_browser_outcome_reviews WHERE revision=1",
        h.md_schema
    )))
    .fetch_one(&h.research.pool)
    .await?;
    let mut barrier = h.research.pool.begin().await?;
    let blocker: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *barrier)
        .await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,0))")
        .bind(format!("browser-outcome/{scope}/{AUDIENCE}/{SCHEMA}"))
        .execute(&mut *barrier)
        .await?;
    let checking = authorize(h, query);
    tokio::pin!(checking);
    let blocked =
        async {
            loop {
                let waiting: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM pg_stat_activity WHERE $1=ANY(pg_blocking_pids(pid)))"
            ).bind(blocker).fetch_one(&h.research.pool).await?;
                if waiting {
                    return Ok::<_, Box<dyn std::error::Error + Send + Sync>>(());
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
    tokio::select! {
        early = &mut checking => return Err(format!("authorization returned before MarketData fence: {early:?}").into()),
        observed = tokio::time::timeout(Duration::from_secs(3), blocked) => observed??,
    }
    grant(h, query, 2, true).await?;
    barrier.commit().await?;
    assert_eq!(checking.await?, 77);
    Ok(())
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL/NATS and real MarketData and Research binaries"]
async fn research_browser_grants_and_marketdata_authority_are_current() -> Result {
    let mut h = Journey::new().await?;
    let tested = AssertUnwindSafe(async {
        sqlx::raw_sql(edgeagent_research_postgres::browser_outcome::MIGRATION)
            .execute(&h.research.pool).await?;
        let observation = read(json!({"kind":"observation"}));
        assert_eq!(authorize(&h, &observation).await?, 77);
        grant(&h, &observation, 1, false).await?;
        grant(&h, &observation, 1, false).await?;
        assert_eq!(authorize(&h, &observation).await?, 0);
        for (field, foreign) in [
            ("scope", json!("foreign")),
            ("audience", json!(ACQUISITION)),
            ("browser_contract", json!("9".repeat(64))),
        ] {
            let mut query = observation.clone();
            query[field] = foreign;
            assert_eq!(authorize(&h, &query).await?, 77);
        }
        grant(&h, &observation, 2, true).await?;
        assert_eq!(authorize(&h, &observation).await?, 77);

        let record = committed_outcome(&mut h, 5).await?;
        let ResearchRecord::Artifact(artifact) = &record else {
            return Err("expected published artifact".into());
        };
        let id = &artifact.request.request_id;
        let digest = record.digest()?;
        let query = read(json!({"kind":"artifact","request_id":id,"digest":digest}));
        assert_eq!(authorize(&h, &query).await?, 77);
        grant(&h, &query, 1, false).await?;
        assert_eq!(authorize(&h, &query).await?, 77);
        let market_review = |revision, decision| -> Result<Vec<u8>> {
            let mut bytes = edgeagent_contracts::canonical_json_bytes(&json!({
                "agreement":ACQUISITION,"audience":AUDIENCE,"browser_contract":SCHEMA,
                "revision":revision,"decision":decision,
                "valid_from_ms":artifact.request.decision_at_ms,"expires_at_ms":artifact.expires_at_ms,
            }))?;
            bytes.push(b'\n');
            Ok(bytes)
        };
        h.input_with_args("market", "offline-browser-outcome-review", &[ACQUISITION], &market_review(1,"allow")?).await?;
        assert_eq!(authorize(&h, &query).await?, 0);
        let mut stale = query.clone();
        stale["subject"]["digest"] = json!("c".repeat(64));
        grant(&h, &stale, 1, false).await?;
        assert_eq!(authorize(&h, &stale).await?, 77);
        revoke_during_owner_check(&h, &query).await?;
        grant(&h, &query, 3, false).await?;
        assert_eq!(authorize(&h, &query).await?, 0);

        let lock = std::fs::OpenOptions::new().read(true).write(true).open(h.root.join("offline.lock"))?;
        lock.try_lock()?;
        assert_eq!(authorize(&h, &query).await?, 75);
        drop(lock);
        h.input_with_args("market", "offline-browser-outcome-review", &[ACQUISITION], &market_review(2,"revoke")?).await?;
        assert_eq!(authorize(&h, &query).await?, 77);
        h.input_with_args("market", "offline-browser-outcome-review", &[ACQUISITION], &market_review(3,"allow")?).await?;
        let closed = ResearchRecord::Lifecycle(ResearchLifecycle {
            scope: "operator".into(), request_id: id.clone(), artifact: digest,
            revision: 1, effective_at_ms: artifact.request.decision_at_ms + 1,
            change: LifecycleChange::Withdrawn,
        });
        h.input("research", "offline-lifecycle", &closed.canonical_bytes()?).await?;
        assert_eq!(authorize(&h, &query).await?, 77);
        let lifecycle = read(json!({"kind":"lifecycle","request_id":id,"digest":closed.digest()?}));
        assert_eq!(authorize(&h, &lifecycle).await?, 77);
        grant(&h, &lifecycle, 1, false).await?;
        assert_eq!(authorize(&h, &lifecycle).await?, 0);
        Ok(())
    })
    .catch_unwind()
    .await;
    h.finish(tested).await?;

    let mut h = Journey::new().await?;
    let tested = AssertUnwindSafe(async {
        sqlx::raw_sql(edgeagent_research_postgres::browser_outcome::MIGRATION)
            .execute(&h.research.pool).await?;
        let record = committed_outcome(&mut h, 6).await?;
        let ResearchRecord::Abstention(abstention) = &record else {
            return Err("expected abstention".into());
        };
        let query = read(json!({"kind":"abstention","request_id":abstention.request.request_id,"digest":record.digest()?}));
        assert_eq!(authorize(&h, &query).await?, 77);
        grant(&h, &query, 1, false).await?;
        assert_eq!(authorize(&h, &query).await?, 0);
        Ok(())
    }).catch_unwind().await;
    h.finish(tested).await
}
