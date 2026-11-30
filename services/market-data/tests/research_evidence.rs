//! Separate worker-process proofs over invented data and an owned PostgreSQL schema.
#![allow(
    clippy::disallowed_methods,
    reason = "Owned test schema inspection and cleanup."
)]
use edgeagent_contracts::{
    evidence::*, research::AbstentionReason, research_acquisition::ResearchEvidence,
};
use edgeagent_market_data_application::AcquisitionLedger;
use edgeagent_market_data_postgres::{PostgresAcquisitionLedger, PostgresResearchEvidence};
use futures_util::{FutureExt, TryStreamExt};
mod research_support;
use research_support::*;

#[tokio::test]
#[ignore = "requires isolated PostgreSQL via EDGEAGENT_POSTGRES_URL"]
async fn browser_outcome_commands_require_independent_current_owner_review() -> Result {
    use edgeagent_contracts::browser_outcome_authorization::{Permit, Request};
    const ACQUISITION: &str = "00000000000000000000000000000001";
    let h = Harness::new().await?;
    let result = std::panic::AssertUnwindSafe(async {
        let research = h.seed("history-v1").await?;
        let event = h.once(&delivery(&research, "browser-outcome")?).await?;
        let ResearchEvidence::Ready { decision, .. } = ResearchEvidence::from_envelope(&event)?
        else {
            return Err("missing ready evidence".into());
        };
        let EvidenceOutcome::Ready { object } = decision.outcome else {
            return Err("missing evidence object".into());
        };
        let request = Request {
            operation: EvidenceId::new(&"1".repeat(32))?,
            scope: research.scope,
            request_id: research.request_id,
            artifact: EvidenceDigest::new(&"a".repeat(64))?,
            decision: EvidenceDigest::new(&"b".repeat(64))?,
            decision_at_ms: research.decision_at_ms,
            acquisition: EvidenceId::new(ACQUISITION)?,
            publication: DailyEvidenceArtifact::hash(&event.to_json()?),
            evidence: object.sha256,
            audience: EvidenceId::new(&"2".repeat(32))?,
            browser_contract: DailyEvidenceArtifact::hash(include_bytes!(
                "../../../crates/contracts/browser/research-outcome/1.0.0/openapi.json"
            )),
        };
        let check = ["offline-browser-outcome-permit", ACQUISITION];
        let admin = ["offline-browser-outcome-review", ACQUISITION];
        let bytes = request.canonical_bytes()?;
        let missing = h.run(&check, Some(&bytes)).await?;
        assert_eq!(missing.status.code(), Some(77));
        assert!(missing.stdout.is_empty());
        let cutoff = request.decision_at_ms;
        let review = |revision, decision, from, until| -> Result<Vec<u8>> {
            let mut bytes = edgeagent_contracts::canonical_json_bytes(&serde_json::json!({
                "audience": request.audience, "browser_contract": request.browser_contract,
                "revision": revision, "decision": decision, "agreement": "3".repeat(32),
                "valid_from_ms": from, "expires_at_ms": until,
            }))?;
            bytes.push(b'\n');
            Ok(bytes)
        };
        let explanation = serde_json::json!({
            "audience": request.audience, "agreement": "3".repeat(32), "revision": 1,
            "decision": "allow", "valid_from_ms": cutoff, "expires_at_ms": cutoff + 60000,
        });
        h.success(
            &["offline-explanation-review", ACQUISITION],
            Some(&serde_json::to_vec(&explanation)?),
        ).await?;
        assert_eq!(h.run(&check, Some(&bytes)).await?.status.code(), Some(77));

        let allow = review(1, "allow", cutoff, cutoff + 60000)?;
        assert!(h.success(&admin, Some(&allow)).await?.is_empty());
        assert!(h.success(&admin, Some(&allow)).await?.is_empty());
        for conflict in [
            review(1, "deny", cutoff, cutoff + 60000)?,
            review(3, "allow", cutoff, cutoff + 60000)?,
            format!(" {}", String::from_utf8(allow.clone())?).into_bytes(),
        ] {
            let refused = h.run(&admin, Some(&conflict)).await?;
            assert!(!refused.status.success() && refused.stdout.is_empty());
        }
        let permit = Permit::decode(&h.success(&check, Some(&bytes)).await?)?;
        permit.bind(&request, permit.checked_at_ms)?;
        assert_eq!(permit.review_revision, 1);
        assert_eq!(permit.expires_at_ms, cutoff + 60000);

        for (field, different) in [
            ("audience", serde_json::json!("9".repeat(32))),
            ("browser_contract", serde_json::json!("9".repeat(64))),
            ("publication", serde_json::json!("9".repeat(64))),
            ("evidence", serde_json::json!("9".repeat(64))),
            ("decision_at_ms", serde_json::json!(cutoff + 1)),
            ("request_id", serde_json::json!("unknown")),
        ] {
            let mut foreign = serde_json::to_value(&request)?;
            foreign[field] = different;
            let foreign: Request = serde_json::from_value(foreign)?;
            let denied = h.run(&check, Some(&foreign.canonical_bytes()?)).await?;
            assert_eq!(denied.status.code(), Some(77), "{field}");
            assert!(denied.stdout.is_empty());
        }

        for (revision, decision, from, until) in [
            (2, "allow", cutoff - 2000, cutoff - 1000),
            (3, "allow", cutoff + 120000, cutoff + 180000),
            (4, "revoke", cutoff, cutoff + 60000),
        ] {
            h.success(&admin, Some(&review(revision, decision, from, until)?)).await?;
            let denied = h.run(&check, Some(&bytes)).await?;
            assert_eq!(denied.status.code(), Some(77));
            assert!(denied.stdout.is_empty());
        }
        h.success(&admin, Some(&review(5, "allow", cutoff, cutoff + 60000)?)).await?;

        let mut untrusted = h.pool.begin().await?;
        sqlx::raw_sql("GRANT INSERT ON edgeagent_browser_outcome_reviews TO pg_read_all_data")
            .execute(&mut *untrusted).await?;
        sqlx::raw_sql("SET LOCAL SESSION AUTHORIZATION pg_read_all_data")
            .execute(&mut *untrusted).await?;
        let refused = sqlx::query(
            "INSERT INTO edgeagent_browser_outcome_reviews
             SELECT rights_scope,audience,browser_contract,6,'allow',agreement,valid_from_ms,expires_at_ms,actor,recorded_at
             FROM edgeagent_browser_outcome_reviews WHERE revision=5"
        ).execute(&mut *untrusted).await.err().ok_or("nonowner inserted review")?;
        assert_eq!(refused.as_database_error().map(sqlx::error::DatabaseError::message),
            Some("browser outcome reviews require append by schema owner"));
        untrusted.rollback().await?;
        for mutation in [
            "UPDATE edgeagent_browser_outcome_reviews SET decision='deny'",
            "DELETE FROM edgeagent_browser_outcome_reviews",
            "TRUNCATE edgeagent_browser_outcome_reviews",
        ] {
            assert!(sqlx::query(mutation).execute(&h.pool).await.is_err());
        }
        let audited: bool = sqlx::query_scalar(
            "SELECT count(*)=5 AND bool_and(actor=session_user AND recorded_at IS NOT NULL)
             FROM edgeagent_browser_outcome_reviews"
        ).fetch_one(&h.pool).await?;
        assert!(audited);

        let objects = h.root.join("objects");
        let hidden = h.root.join("hidden-objects");
        std::fs::rename(&objects, &hidden)?;
        std::fs::create_dir(&objects)?;
        let unavailable = h.run(&check, Some(&bytes)).await?;
        std::fs::remove_dir(&objects)?;
        std::fs::rename(&hidden, &objects)?;
        assert_eq!(unavailable.status.code(), Some(75));
        assert!(unavailable.stdout.is_empty());

        let owner = PostgresResearchEvidence::new(h.pool.clone()).owner_record(&request.acquisition).await?;
        PostgresAcquisitionLedger::new(h.pool.clone()).revoke_evidence_scope(&owner.retention_scope()?).await?;
        let denied = h.run(&check, Some(&bytes)).await?;
        assert_eq!(denied.status.code(), Some(77));
        assert!(denied.stdout.is_empty());
        Ok(())
    })
    .catch_unwind()
    .await;
    h.finish(result).await
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL via EDGEAGENT_POSTGRES_URL"]
async fn pending_research_restarts_and_reordered_duplicates_reuse_one_acquisition() -> Result {
    let h = Harness::new().await?;
    let result = std::panic::AssertUnwindSafe(async {
        let request = h.seed("history-v1").await?;
        let first = delivery(&request, "delivery-1")?;
        let bridge = PostgresResearchEvidence::new(h.pool.clone());
        let owner = bridge
            .owner_record(&EvidenceId::new("00000000000000000000000000000001")?)
            .await?;
        // Persist a pending binding, then lose all worker state before starting another process.
        assert!(bridge.reserve(&first, &owner).await?.publication.is_none());
        // Simulate restart after the acquisition attempt marker as well as correlation reservation.
        PostgresAcquisitionLedger::new(h.pool.clone())
            .begin_attempt(owner.command(), 1)
            .await?;
        let one = h.once(&first).await?;
        assert!(matches!(
            ResearchEvidence::from_envelope(&one)?,
            ResearchEvidence::Ready { .. }
        ));
        let owner_lock = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(h.root.join("offline.lock"))?;
        owner_lock.try_lock()?;
        // Exceed pipe capacity so an early lock refusal deterministically closes stdin.
        let busy_input = vec![b' '; 1_048_576];
        let busy = h
            .run(
                &["offline-research-read", "00000000000000000000000000000001"],
                Some(&busy_input),
            )
            .await?;
        assert_eq!(busy.status.code(), Some(75));
        assert!(busy.stdout.is_empty());
        drop(owner_lock);
        let exported = h
            .run(
                &["offline-research-read", "00000000000000000000000000000001"],
                Some(&one.to_json()?),
            )
            .await?;
        assert!(exported.status.success());
        let ResearchEvidence::Ready { decision, .. } = ResearchEvidence::from_envelope(&one)?
        else {
            return Err("ready".into());
        };
        let EvidenceOutcome::Ready { object } = &decision.outcome else {
            return Err("object".into());
        };
        DailyEvidenceArtifact::decode(&exported.stdout, &object.sha256)?;
        let duplicate = delivery(&request, "delivery-2")?;
        assert_eq!(h.once(&duplicate).await?.to_json()?, one.to_json()?);
        assert_eq!(h.once(&first).await?.to_json()?, one.to_json()?);
        assert_eq!(
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM edgeagent_acquisitions")
                .fetch_one(&h.pool)
                .await?,
            1
        );
        assert_eq!(
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM edgeagent_research_evidence")
                .fetch_one(&h.pool)
                .await?,
            1
        );
        assert_eq!(
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM edgeagent_message_outbox")
                .fetch_one(&h.pool)
                .await?,
            2
        );
        let objects =
            object_store::local::LocalFileSystem::new_with_prefix(h.root.join("objects"))?;
        use object_store::ObjectStore as _;
        assert_eq!(objects.list(None).try_collect::<Vec<_>>().await?.len(), 1);
        let mut changed = request.clone();
        changed.lookback_sessions = 4;
        assert!(
            !h.run(
                &["offline-research-once", "00000000000000000000000000000001"],
                Some(&delivery(&changed, "changed")?.to_json()?)
            )
            .await?
            .status
            .success()
        );
        let mut wrong: serde_json::Value = serde_json::from_slice(&first.to_json()?)?;
        wrong["correlationid"] = "foreign".into();
        assert!(
            !h.run(
                &["offline-research-once", "00000000000000000000000000000001"],
                Some(&serde_json::to_vec(&wrong)?)
            )
            .await?
            .status
            .success()
        );
        assert!(
            sqlx::query("DELETE FROM edgeagent_research_evidence")
                .execute(&h.pool)
                .await
                .is_err()
        );
        let ledger = PostgresAcquisitionLedger::new(h.pool.clone());
        ledger
            .revoke_evidence_scope(&owner.retention_scope()?)
            .await?;
        let denied = h
            .run(
                &["offline-research-read", "00000000000000000000000000000001"],
                Some(&one.to_json()?),
            )
            .await?;
        assert_eq!(denied.status.code(), Some(77));
        assert!(denied.stdout.is_empty());
        ledger.retire_due_evidence(16).await?;
        assert!(bridge.denied(&first).await?);
        for table in [
            "edgeagent_research_evidence",
            "edgeagent_message_outbox",
            "edgeagent_message_inbox",
        ] {
            let count: i64 =
                sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT count(*) FROM {table}")))
                    .fetch_one(&h.pool)
                    .await?;
            assert_eq!(count, 0, "retirement erases {table}");
        }
        h.success(
            &[
                "offline-seed",
                "00000000000000000000000000000002",
                "history-v1",
            ],
            None,
        )
        .await?;
        let another = bridge
            .owner_record(&EvidenceId::new("00000000000000000000000000000002")?)
            .await?;
        assert!(bridge.reserve(&first, &another).await.is_err());
        Ok(())
    })
    .catch_unwind()
    .await;
    h.finish(result).await
}
#[tokio::test]
#[ignore = "requires isolated PostgreSQL via EDGEAGENT_POSTGRES_URL"]
async fn unsupported_selection_and_revoked_owner_rights_abstain_without_objects() -> Result {
    let h = Harness::new().await?;
    let result = std::panic::AssertUnwindSafe(async {
        let mut request = h.seed("history-v1").await?;
        request.lookback_sessions = 6;
        let event = h.once(&delivery(&request, "unsupported")?).await?;
        assert!(matches!(
            ResearchEvidence::from_envelope(&event)?,
            ResearchEvidence::Abstained {
                reason: AbstentionReason::InsufficientHistory,
                ..
            }
        ));
        let mut outside = request.clone();
        outside.request_id = "unsupported-instrument".into();
        outside.lookback_sessions = 5;
        outside.instruments = vec![format!("{:032x}", 2)];
        assert!(matches!(
            ResearchEvidence::from_envelope(&h.once(&delivery(&outside, "outside")?).await?)?,
            ResearchEvidence::Abstained {
                reason: AbstentionReason::UnsupportedUniverse,
                ..
            }
        ));
        let record = PostgresResearchEvidence::new(h.pool.clone())
            .owner_record(&EvidenceId::new("00000000000000000000000000000001")?)
            .await?;
        PostgresAcquisitionLedger::new(h.pool.clone())
            .revoke_evidence_scope(&record.retention_scope()?)
            .await?;
        request.request_id = "denied".into();
        request.lookback_sessions = 5;
        let event = h.once(&delivery(&request, "denied")?).await?;
        assert!(matches!(
            ResearchEvidence::from_envelope(&event)?,
            ResearchEvidence::Abstained {
                reason: AbstentionReason::MissingEntitlement,
                ..
            }
        ));
        assert_eq!(
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM edgeagent_acquisition_receipts")
                .fetch_one(&h.pool)
                .await?,
            0
        );
        use object_store::ObjectStore as _;
        let objects =
            object_store::local::LocalFileSystem::new_with_prefix(h.root.join("objects"))?;
        assert_eq!(objects.list(None).try_collect::<Vec<_>>().await?.len(), 0);
        Ok(())
    })
    .catch_unwind()
    .await;
    h.finish(result).await
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL via EDGEAGENT_POSTGRES_URL"]
async fn incomplete_owner_history_abstains_without_a_ready_reference() -> Result {
    let h = Harness::new().await?;
    let result = std::panic::AssertUnwindSafe(async {
        let request = h.seed("history-missing-v1").await?;
        let event = h.once(&delivery(&request, "missing-history")?).await?;
        assert!(matches!(
            ResearchEvidence::from_envelope(&event)?,
            ResearchEvidence::Abstained {
                reason: AbstentionReason::InvalidEvidence,
                ..
            }
        ));
        assert_eq!(
            h.once(&delivery(&request, "retry-missing")?)
                .await?
                .to_json()?,
            event.to_json()?
        );
        assert_eq!(
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM edgeagent_acquisition_receipts")
                .fetch_one(&h.pool)
                .await?,
            1
        );
        use object_store::ObjectStore as _;
        let objects =
            object_store::local::LocalFileSystem::new_with_prefix(h.root.join("objects"))?;
        assert_eq!(objects.list(None).try_collect::<Vec<_>>().await?.len(), 0);
        Ok(())
    })
    .catch_unwind()
    .await;
    h.finish(result).await
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL via EDGEAGENT_POSTGRES_URL"]
async fn policy_companions_preserve_daily_evidence_and_distinguish_synthetic_coverage() -> Result {
    use edgeagent_contracts::policy_evidence::{EventCoverage, PolicyEvidence};
    for recipe in ["history-v1", "policy-history-v1"] {
        let h = Harness::new().await?;
        let result = std::panic::AssertUnwindSafe(async {
            let mut request = h.seed(recipe).await?;
            // Explicit future synthetic cutoff covers this process's acquisition time.
            request.decision_at_ms += 60_000;
            let event = h.once(&delivery(&request, "policy-delivery")?).await?;
            let input = event.to_json()?;
            let daily = h
                .success(
                    &["offline-research-read", "00000000000000000000000000000001"],
                    Some(&input),
                )
                .await?;
            let bytes = h
                .success(
                    &[
                        "offline-research-policy-read",
                        "00000000000000000000000000000001",
                    ],
                    Some(&input),
                )
                .await?;
            let companion = PolicyEvidence::decode(&bytes)?;
            let PolicyEvidence::V1 {
                request: bound,
                daily: retained,
                events,
            } = &companion;
            assert!(bound == &request);
            assert_eq!(retained.bytes(), daily);
            assert_eq!(retained.data().bars.len(), 6);
            assert!(
                matches!(events,EventCoverage::SyntheticComplete{events,..} if events.is_empty())
                    == (recipe == "policy-history-v1")
            );
            assert_eq!(
                bytes,
                h.success(
                    &[
                        "offline-research-policy-read",
                        "00000000000000000000000000000001"
                    ],
                    Some(&input)
                )
                .await?
            );
            // Revoke the actual owner before another export; references grant no continuing rights.
            let owner = PostgresResearchEvidence::new(h.pool.clone())
                .owner_record(&EvidenceId::new("00000000000000000000000000000001")?)
                .await?;
            PostgresAcquisitionLedger::new(h.pool.clone())
                .revoke_evidence_scope(&owner.retention_scope()?)
                .await?;
            let denied = h
                .run(
                    &[
                        "offline-research-policy-read",
                        "00000000000000000000000000000001",
                    ],
                    Some(&input),
                )
                .await?;
            assert_eq!(denied.status.code(), Some(77));
            assert!(denied.stdout.is_empty());
            Ok(())
        })
        .catch_unwind()
        .await;
        h.finish(result).await?;
    }
    Ok(())
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL via EDGEAGENT_POSTGRES_URL"]
async fn explanation_authorization_requires_current_exact_owner_review() -> Result {
    const ACQUISITION: &str = "00000000000000000000000000000001";
    const AUDIENCE: &str = "00000000000000000000000000000002";
    let h = Harness::new().await?;
    let result = std::panic::AssertUnwindSafe(async {
        let request = h.seed("history-v1").await?;
        let event = h.once(&delivery(&request, "serving")?).await?;
        let input = event.to_json()?;
        let check = ["offline-explanation-authorize", ACQUISITION, AUDIENCE];
        let review = ["offline-explanation-review", ACQUISITION];
        let now: i64 =
            sqlx::query_scalar("SELECT floor(extract(epoch FROM clock_timestamp())*1000)::bigint")
                .fetch_one(&h.pool)
                .await?;
        let record = |revision, decision: &str, expires_at_ms| {
            serde_json::json!({
                "audience": AUDIENCE,
                "agreement": "00000000000000000000000000000003",
                "revision": revision,
                "decision": decision,
                "valid_from_ms": now - 10000,
                "expires_at_ms": expires_at_ms,
            })
            .to_string()
        };
        let expired = record(2, "allow", now - 1);
        let allowed = record(1, "allow", now + 60000);
        assert_eq!(h.run(&check, Some(&input)).await?.status.code(), Some(77));
        assert!(
            h.success(&review, Some(allowed.as_bytes()))
                .await?
                .is_empty()
        );
        assert!(
            h.success(&review, Some(allowed.as_bytes()))
                .await?
                .is_empty()
        );
        assert!(h.success(&check, Some(&input)).await?.is_empty());
        let permit=h.success(&["offline-explanation-permit",ACQUISITION,AUDIENCE],Some(&input)).await?;
        let permit:edgeagent_contracts::explanation::ServingPermit=serde_json::from_slice(&permit)?;
        assert_eq!(permit.acquisition,ACQUISITION);
        assert_eq!(permit.audience,AUDIENCE);
        assert!(permit.checked_at_ms>=now);
        assert!(permit.expires_at_ms>permit.checked_at_ms && permit.expires_at_ms<=now+60000);

        let wrong = ["offline-explanation-authorize", ACQUISITION, ACQUISITION];
        assert_eq!(h.run(&wrong, Some(&input)).await?.status.code(), Some(77));
        let mut forged: serde_json::Value = serde_json::from_slice(&input)?;
        forged["data"]["decision"]["outcome"]["object"]["rights"]["revision"] = "2".into();
        let forged = h.run(&check, Some(&serde_json::to_vec(&forged)?)).await?;
        assert!(!forged.status.success());
        assert!(forged.stdout.is_empty());

        h.success(&review, Some(expired.as_bytes())).await?;
        assert_eq!(h.run(&check, Some(&input)).await?.status.code(), Some(77));
        assert!(
            !h.run(&review, Some(allowed.as_bytes()))
                .await?
                .status
                .success()
        );
        h.success(&review, Some(record(3, "revoke", now + 60000).as_bytes()))
            .await?;
        assert_eq!(h.run(&check, Some(&input)).await?.status.code(), Some(77));
        h.success(&review, Some(record(4, "allow", now + 60000).as_bytes()))
            .await?;
        assert!(h.success(&check, Some(&input)).await?.is_empty());
        let permit=h.success(&["offline-explanation-permit",ACQUISITION,AUDIENCE],Some(&input)).await?;
        let permit:edgeagent_contracts::explanation::ServingPermit=serde_json::from_slice(&permit)?;
        assert_eq!(permit.acquisition,ACQUISITION);
        assert_eq!(permit.audience,AUDIENCE);
        assert!(permit.checked_at_ms>=now);
        assert!(permit.expires_at_ms>permit.checked_at_ms && permit.expires_at_ms<=now+60000);

        let mut untrusted = h.pool.begin().await?;
        sqlx::raw_sql("GRANT INSERT ON edgeagent_explanation_serving_reviews TO pg_read_all_data")
            .execute(&mut *untrusted).await?;
        sqlx::raw_sql("SET LOCAL SESSION AUTHORIZATION pg_read_all_data")
            .execute(&mut *untrusted).await?;
        let insertion = sqlx::query(
            "INSERT INTO edgeagent_explanation_serving_reviews(rights_scope,audience,revision,decision,agreement,valid_from_ms,expires_at_ms,actor)
             SELECT rights_scope,audience,5,'allow',agreement,valid_from_ms,expires_at_ms,actor FROM edgeagent_explanation_serving_reviews WHERE revision=4"
        ).execute(&mut *untrusted).await.err().ok_or("nonowner inserted review")?;
        assert_eq!(insertion.as_database_error().map(sqlx::error::DatabaseError::message),
            Some("serving reviews require append by schema owner"));
        untrusted.rollback().await?;

        let objects = h.root.join("objects");
        let hidden = h.root.join("hidden-objects");
        std::fs::rename(&objects, &hidden)?;
        std::fs::create_dir(&objects)?;
        let unavailable = h.run(&check, Some(&input)).await?;
        std::fs::remove_dir(&objects)?;
        std::fs::rename(&hidden, &objects)?;
        assert_eq!(unavailable.status.code(), Some(75));
        assert!(unavailable.stdout.is_empty());
        assert!(
            sqlx::query("UPDATE edgeagent_explanation_serving_reviews SET decision='allow'")
                .execute(&h.pool)
                .await
                .is_err()
        );

        let owner = PostgresResearchEvidence::new(h.pool.clone())
            .owner_record(&EvidenceId::new(ACQUISITION)?)
            .await?;
        PostgresAcquisitionLedger::new(h.pool.clone())
            .revoke_evidence_scope(&owner.retention_scope()?)
            .await?;
        let denied = h.run(&check, Some(&input)).await?;
        assert_eq!(denied.status.code(), Some(77));
        assert!(denied.stdout.is_empty());
        Ok(())
    })
    .catch_unwind()
    .await;
    h.finish(result).await
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL via EDGEAGENT_POSTGRES_URL"]
async fn model_disclosure_commands_require_independent_current_owner_review() -> Result {
    const ACQUISITION: &str = "00000000000000000000000000000001";
    const AUDIENCE: &str = "00000000000000000000000000000002";
    let h = Harness::new().await?;
    let result=std::panic::AssertUnwindSafe(async {
        use edgeagent_contracts::{explanation::Anchor,model_disclosure::{Request,Permit,Purpose}};
        let research=h.seed("history-v1").await?;let event=h.once(&delivery(&research,"model-delivery")?).await?;
        let ResearchEvidence::Ready{decision,..}=ResearchEvidence::from_envelope(&event)? else {return Err("ready".into());};
        let EvidenceOutcome::Ready{object}=decision.outcome else {return Err("object".into());};
        let request=Request{operation:EvidenceId::new(&"1".repeat(32))?,anchor:Anchor{scope:research.scope.clone(),artifact:"a".repeat(64),decision:"b".repeat(64)},research,acquisition:EvidenceId::new(ACQUISITION)?,publication:DailyEvidenceArtifact::hash(&event.to_json()?).as_str().into(),evidence:object.sha256,audience:"local-model".into(),purpose:Purpose::ModelDisclosure,profile:serde_json::from_value(serde_json::json!({"deployment":{"runtime":"a".repeat(64),"weights":"b".repeat(64)},"settings":{"seed":1,"temperature_milli":0,"max_output_tokens":512,"timeout_ms":1000},"prompt":"c".repeat(64),"validator":"d".repeat(64),"renderer":"e".repeat(64),"tools":"none"}))?,input_contract:"e".repeat(64),input:"f".repeat(64)};
        let command=["offline-model-disclosure-permit",ACQUISITION];let bytes=request.canonical_bytes()?;
        let missing=h.run(&command,Some(&bytes)).await?;assert_eq!(missing.status.code(),Some(77));assert!(missing.stdout.is_empty());
        let review=|revision,decision|->Result<Vec<u8>> {
            let value=serde_json::json!({"request":request,"revision":revision,"decision":decision,"agreement":"3".repeat(32),"valid_from_ms":request.research.decision_at_ms,"expires_at_ms":request.research.decision_at_ms+60000});
            let mut bytes=edgeagent_contracts::canonical_json_bytes(&value)?;bytes.push(b'\n');Ok(bytes)
        };
        let admin=["offline-model-disclosure-review",ACQUISITION];
        let allowed=review(1,"allow")?;h.success(&admin,Some(&allowed)).await?;h.success(&admin,Some(&allowed)).await?;
        let permit=Permit::decode(&h.success(&command,Some(&bytes)).await?)?;permit.bind(&request,permit.checked_at_ms)?;
        for invalid in [vec![b' ';10241], format!(" {}",String::from_utf8(allowed.clone())?).into_bytes(), String::from_utf8(allowed.clone())?.replace("\"revision\":1", "\"revision\":1,\"revision\":1").into_bytes(), String::from_utf8(allowed.clone())?.replace("\"revision\":1", "\"unknown\":true,\"revision\":1").into_bytes()] {
            let refused=h.run(&admin,Some(&invalid)).await?;assert!(!refused.status.success());assert!(refused.stdout.is_empty());
        }

        let wrong=h.run(&["offline-model-disclosure-permit",AUDIENCE],Some(&bytes)).await?;assert_eq!(wrong.status.code(),Some(77));assert!(wrong.stdout.is_empty());
        h.success(&admin,Some(&review(2,"revoke")?)).await?;
        let denied=h.run(&command,Some(&bytes)).await?;assert_eq!(denied.status.code(),Some(77));assert!(denied.stdout.is_empty());
        Ok(())
    }).catch_unwind().await;
    h.finish(result).await
}
