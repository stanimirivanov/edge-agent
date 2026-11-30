//! Real independently spawned workers and PostgreSQL. No mock transaction proof.
#[path = "accounts/fixture.rs"]
mod fixture;
use edgeagent_contracts::simulation::AdmissionStatus;
use fixture::{Database, Error};
use futures_util::FutureExt;
use std::panic::AssertUnwindSafe;

#[tokio::test]
#[ignore = "requires isolated EDGEAGENT_POSTGRES_URL"]
async fn legacy_audit_and_projection_survive_upgrade_with_the_old_writer_fenced()
-> Result<(), Error> {
    use edgeagent_audit_projector::account::AccountStore;
    let mut legacy = Database::new_legacy().await?;
    let result = AssertUnwindSafe(async {
        legacy
            .spawn_legacy(0, "legacy-upgrade-seed")?
            .success()
            .await?;
        let expected = legacy.legacy_audit_frames().await?;
        assert_eq!(expected.len(), 2);
        let pool = legacy.prepare_projector_before_reports().await?;
        let store = AccountStore::new(pool, "offline".into(), 10)?;
        let original = store
            .apply(&expected[0], expected[1].clone())
            .await?
            .checkpoint()?;

        legacy.prove_legacy_write_allowed().await?;
        legacy.upgrade_and_fence_legacy_writer().await?;
        legacy
            .spawn_legacy(1, "legacy-fenced")?
            .failure("admission_storage")
            .await?;
        legacy.prove_legacy_write_denied().await?;
        assert_eq!(legacy.legacy_audit_frames().await?, expected);
        legacy
            .evaluation_refusal(None, 8, 1, "evaluation_history_missing")
            .await?;
        let upgraded = AccountStore::new(
            legacy.account_projector_pool(false).await?,
            "offline".into(),
            10,
        )?;
        assert_eq!(
            upgraded
                .read(&expected[0])
                .await?
                .ok_or("upgraded view missing")?
                .checkpoint()?,
            original
        );
        legacy
            .spawn_successor(1, "current-after-cutover")
            .await?
            .success()
            .await?;
        let trace = legacy.evaluation_page(Some(1), 1, 1).await?;
        assert_eq!(trace.owner_revision, 2);
        assert_eq!(trace.samples[0].frame.state().revision, 2);
        assert_eq!(legacy.legacy_audit_frames().await?[..2], expected);
        Ok(())
    })
    .catch_unwind()
    .await;
    legacy.finish(result).await
}

#[tokio::test]
#[ignore = "requires isolated EDGEAGENT_POSTGRES_URL"]
async fn frozen_evaluation_is_registered_before_execution_and_replays_exact_owner_traces()
-> Result<(), Error> {
    use edgeagent_audit_domain::evaluation::{EvaluationCase, EvaluationPlan, SensitivityAxis::*};
    use edgeagent_audit_projector::{
        account::AccountStore,
        error::{Error as EvaluationStoreError, Kind},
        evaluation::EvaluationStore,
    };
    use edgeagent_event_spine_conformance::accounts::{Scenario, at};

    let cases = [
        ("execution-settlement-call-itm", Baseline),
        ("execution-settlement-call-itm@cost", Cost),
        ("execution-settlement-call-itm@latency", Latency),
        ("execution-settlement-call-itm@liquidity", Liquidity),
    ];
    let baseline = Scenario::new(cases[0].0)?;
    let specs = cases
        .iter()
        .map(|(name, axis)| {
            let scenario = Scenario::new(name)?;
            let context = scenario.context(1)?;
            let execution = scenario.execution(&context)?;
            let settlement = scenario.settlement(&execution)?;
            Ok::<_, Error>(EvaluationCase::new(
                *axis,
                scenario.execution_profile()?,
                context.configuration(),
                execution.binding(),
                Some((
                    scenario.settlement_evidence_identity()?,
                    settlement.binding(),
                )),
                9,
            ))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let plan = EvaluationPlan::new(baseline.run_manifest(), at(-1)?, (at(0)?, at(126)?), &specs)?;

    let mut database = Database::new("cash").await?;
    let mut owners = Vec::new();
    let result = AssertUnwindSafe(async {
        let pool = database.prepare_evaluation_store().await?;
        let store = EvaluationStore::new(pool.clone(), "offline".into())?;
        let observer = EvaluationStore::new(
            database.account_projector_pool(false).await?,
            "offline".into(),
        )?;
        assert!(!observer.registered(&plan).await?);
        let report = store
            .run(&plan, async || {
                assert!(observer.registered(&plan).await?);
                assert!(observer.report(&plan).await?.is_none());
                async {
                    for (case, _) in cases {
                        owners.push(Database::new(case).await?);
                        let owner = owners.last_mut().ok_or("owner fixture")?;
                        for index in 0..9 {
                            owner
                                .spawn(index, "apply", 1, &format!("evaluation-{index}"))?
                                .success()
                                .await?;
                        }
                    }
                    let mut traces = Vec::new();
                    for owner in &mut owners {
                        traces.push(owner.evaluation_trace().await?);
                    }
                    Ok::<_, Error>(traces)
                }
                .await
                .map_err(|error| {
                    eprintln!("synthetic evaluation fixture failed: {error}");
                    EvaluationStoreError::new(Kind::Storage)
                })
            })
            .await?;
        let json: serde_json::Value = serde_json::from_slice(&report.bytes)?;
        assert_eq!(json["uncertainty"], "not_estimated_single_synthetic_path");
        assert_eq!(json["cases"].as_array().map(Vec::len), Some(4));
        let mut traces = Vec::new();
        for owner in &mut owners {
            traces.push(owner.evaluation_trace().await?);
        }
        let replayed = observer.retain(&plan, &traces).await?;
        assert_eq!(replayed.bytes, report.bytes);
        assert_eq!(replayed.digest, report.digest);
        let recovered = observer
            .run(&plan, async || {
                Err(EvaluationStoreError::new(Kind::Invalid))
            })
            .await?;
        assert_eq!(recovered.bytes, report.bytes);
        assert_eq!(recovered.digest, report.digest);

        let incomplete =
            EvaluationPlan::new(baseline.run_manifest(), at(-2)?, (at(0)?, at(126)?), &specs)?;
        let Err(failure) = store.run(&incomplete, async || Ok(Vec::new())).await else {
            return Err("an incomplete census produced a report".into());
        };
        assert_eq!(failure.kind(), Kind::Invalid);
        assert!(observer.registered(&incomplete).await?);
        assert!(observer.report(&incomplete).await?.is_none());
        let Err(pending) = observer
            .run(&incomplete, async || {
                Err(EvaluationStoreError::new(Kind::Invalid))
            })
            .await
        else {
            return Err("an incomplete registration was reported as complete".into());
        };
        assert_eq!(pending.kind(), Kind::Gap);
        assert!(observer.report(&incomplete).await?.is_none());

        let account = AccountStore::new(pool, "offline".into(), 8193)?;
        let original = account.catch_up(async |after, limit| owners[0].projector_owner_page(after, limit).await).await?.checkpoint()?;
        database.prove_reader_rollback(&mut owners[0], plan.digest().bytes(), &report, &original).await?;
        assert_eq!(account.read(&traces[0].records[0].0).await?
            .ok_or("checkpoint lost during reader rollback")?.checkpoint()?, original);
        assert_eq!(observer.report(&plan).await?.ok_or("report lost during reader rollback")?.bytes, report.bytes);
        database.with_restored_evaluation(&owners, async |pool: sqlx::PgPool, restored: Vec<edgeagent_audit_projector::evaluation::OwnerTrace>| {
            assert_eq!(restored.len(), traces.len());
            for (restored, source) in restored.iter().zip(&traces) {
                assert_eq!(restored.owner_revision, source.owner_revision);
                assert_eq!(restored.records, source.records);
            }
            let store = EvaluationStore::new(pool.clone(), "offline".into())?;
            let retained = store.report(&plan).await?.ok_or("restored report absent")?;
            assert_eq!(retained.bytes, report.bytes);
            assert_eq!(retained.digest, report.digest);
            assert!(store.registered(&incomplete).await?);
            assert!(store.report(&incomplete).await?.is_none());
            assert_eq!(store.retain(&plan, &restored).await?.bytes, report.bytes);

            let baseline = &restored[0].records;
            let genesis = &baseline[0].0;
            let account = AccountStore::new(pool.clone(), "offline".into(), 8193)?;
            assert_eq!(account.read(genesis).await?.ok_or("restored checkpoint absent")?.checkpoint()?, original);
            let empty = AccountStore::new(pool, "rebuild".into(), 8193)?;
            assert!(empty.read(genesis).await?.is_none());
            for (frame, _) in baseline {
                empty.apply(genesis, frame.clone()).await?;
            }
            assert_eq!(empty.read(genesis).await?.ok_or("rebuilt checkpoint absent")?.checkpoint()?, original);
            Ok(())
        }).await?;
        Ok(())
    })
    .catch_unwind()
    .await;
    for owner in owners {
        owner.finish(Ok(Ok(()))).await?;
    }
    database.finish(result).await
}

#[tokio::test]
#[ignore = "requires isolated EDGEAGENT_POSTGRES_URL"]
async fn account_projection_resumes_after_restart_and_ignores_duplicate_delivery()
-> Result<(), Error> {
    use edgeagent_audit_projector::account::AccountStore;
    let mut database = Database::new("cash").await?;
    let result = AssertUnwindSafe(async {
        database
            .spawn(0, "apply", 1, "projection-first")?
            .success()
            .await?;
        let frames = database.audit_frames().await?;
        let pool = database.prepare_account_projector(false).await?;
        let store = AccountStore::new(pool.clone(), "offline".into(), 10)?;
        let committed = store.apply(&frames[0], frames[1].clone()).await?;
        assert_eq!(committed.state().revision, 1);
        assert_eq!(committed.state().orders.len(), 1);
        let checkpoint = committed.checkpoint()?;
        drop(store);
        pool.close().await;

        let restarted = AccountStore::new(
            database.account_projector_pool(false).await?,
            "offline".into(),
            10,
        )?;
        let recovered = restarted
            .read(&frames[0])
            .await?
            .ok_or("projection missing after restart")?;
        assert_eq!(recovered.checkpoint()?, checkpoint);
        assert_eq!(
            restarted
                .apply(&frames[0], frames[1].clone())
                .await?
                .checkpoint()?,
            checkpoint
        );
        Ok(())
    })
    .catch_unwind()
    .await;
    database.finish(result).await
}

#[tokio::test]
#[ignore = "requires isolated EDGEAGENT_POSTGRES_URL"]
async fn account_projection_backfills_a_gap_and_matches_a_clean_rebuild() -> Result<(), Error> {
    use edgeagent_audit_projector::{account::AccountStore, error::Kind};
    let mut database = Database::new("execution").await?;
    let result = AssertUnwindSafe(async {
        for index in 0..9 {
            database
                .spawn(index, "apply", 1, &format!("projector-source-{index}"))?
                .success()
                .await?;
        }
        let frames = database.audit_frames().await?;
        let genesis = frames.first().ok_or("owner genesis")?;
        let late = frames.last().ok_or("owner tail")?;
        let store = AccountStore::new(
            database.prepare_account_projector(false).await?,
            "offline".into(),
            10,
        )?;
        let first = store
            .apply(genesis, frames[1].clone())
            .await?
            .checkpoint()?;
        let Err(gap) = store.apply(genesis, late.clone()).await else {
            return Err("projector accepted a delivery with a gap".into());
        };
        assert_eq!(gap.kind(), Kind::Gap);
        assert_eq!(
            store
                .read(genesis)
                .await?
                .ok_or("previous view")?
                .checkpoint()?,
            first
        );

        let caught_up = store
            .catch_up(async |after, limit| database.projector_owner_page(after, limit).await)
            .await?;
        let checkpoint = caught_up.checkpoint()?;
        assert_eq!(caught_up.state(), late.state());
        assert_eq!(caught_up.state().cash_cents, 23_999);
        assert!(
            caught_up
                .state()
                .orders
                .iter()
                .any(|order| order.status == "cancelled" && order.filled == 1)
        );
        assert_eq!(
            store.apply(genesis, late.clone()).await?.checkpoint()?,
            checkpoint
        );

        let empty = AccountStore::new(
            database.prepare_account_projector(true).await?,
            "offline".into(),
            10,
        )?;
        assert!(empty.read(genesis).await?.is_none());
        let rebuilt = empty
            .catch_up(async |after, limit| database.projector_owner_page(after, limit).await)
            .await?;
        assert_eq!(rebuilt.checkpoint()?, checkpoint);
        Ok(())
    })
    .catch_unwind()
    .await;
    database.finish(result).await
}

#[tokio::test]
#[ignore = "requires isolated EDGEAGENT_POSTGRES_URL"]
async fn owner_exports_each_audit_revision_with_its_original_run_checkpoint() -> Result<(), Error> {
    let mut database = Database::new("execution-settlement-call-itm").await?;
    let result = AssertUnwindSafe(async {
        for index in 0..9 {
            database
                .spawn(index, "apply", 1, &format!("trace-{index}"))?
                .success()
                .await?;
        }
        let original = database.audit_frames().await?;
        assert_eq!(original.len(), 10);
        database
            .evaluation_refusal(None, 3, 2, "audit_unauthorized")
            .await?;
        let mut after = None;
        for expected in original.chunks(3) {
            let page = database.evaluation_page(after, 3, 1).await?;
            assert_eq!(page.owner_revision, 9);
            assert_eq!(page.samples.len(), expected.len());
            for (sample, frame) in page.samples.iter().zip(expected) {
                assert_eq!(&sample.frame, frame);
                let revision = frame.state().revision as usize;
                let clock = database.evaluation_checkpoint_time(&sample.checkpoint)?;
                assert_eq!(clock, [0, 1, 1, 1, 2, 2, 121, 122, 125, 126][revision]);
                after = Some(frame.state().revision);
            }
        }
        assert!(
            database
                .evaluation_page(after, 3, 1)
                .await?
                .samples
                .is_empty()
        );
        database.substitute_evaluation_checkpoint(9, 0).await?;
        database
            .evaluation_refusal(Some(8), 3, 1, "evaluation_checkpoint_invalid")
            .await?;
        Ok(())
    })
    .catch_unwind()
    .await;
    database.finish(result).await
}

#[tokio::test]
#[ignore = "requires isolated EDGEAGENT_POSTGRES_URL"]
async fn owner_refuses_a_continuation_after_the_pinned_high_water_changes() -> Result<(), Error> {
    let mut database = Database::new("cash").await?;
    let result = AssertUnwindSafe(async {
        database
            .spawn(0, "apply", 1, "pinned-water-seed")?
            .success()
            .await?;
        let first = database.audit_page(None, 1, 1).await?;
        let pinned = first.owner_revision;
        assert_eq!(first.frames[0].state().revision, 0);
        let cursor = pinned;
        assert!(
            database
                .pinned_audit_page(cursor, pinned)
                .await?
                .frames
                .is_empty()
        );
        database
            .spawn(1, "apply", 1, "pinned-water")?
            .success()
            .await?;
        let Err(error) = database.pinned_audit_page(cursor, pinned).await else {
            return Err("a changed high-water must refuse the continuation".into());
        };
        let failure = error.downcast::<edgeagent_messaging::HandlerFailure>()?;
        assert_eq!(failure.code().as_str(), "audit_high_water_changed");
        Ok(())
    })
    .catch_unwind()
    .await;
    database.finish(result).await
}

#[tokio::test]
#[ignore = "requires isolated EDGEAGENT_POSTGRES_URL"]
async fn audit_export_refuses_a_short_page_at_the_owner_high_water() -> Result<(), Error> {
    let mut database = Database::new("cash").await?;
    let result = AssertUnwindSafe(async {
        for index in 0..2 {
            database
                .spawn(index, "apply", 1, &format!("audit-tail-gap-{index}"))?
                .success()
                .await?;
        }
        database.remove_audit_revision(2).await?;
        let Err(error) = database.audit_page(None, 8, 1).await else {
            return Err("an incomplete page must not be exported".into());
        };
        let failure = error.downcast::<edgeagent_messaging::HandlerFailure>()?;
        assert_eq!(failure.code().as_str(), "audit_history_missing");
        Ok(())
    })
    .catch_unwind()
    .await;
    database.finish(result).await
}

#[tokio::test]
#[ignore = "requires isolated EDGEAGENT_POSTGRES_URL"]
async fn evaluation_export_refuses_a_short_page_at_the_owner_high_water() -> Result<(), Error> {
    let mut database = Database::new("cash").await?;
    let result = AssertUnwindSafe(async {
        for index in 0..2 {
            database
                .spawn(index, "apply", 1, &format!("trace-gap-{index}"))?
                .success()
                .await?;
        }
        database.remove_audit_revision(2).await?;
        database
            .evaluation_refusal(None, 8, 1, "evaluation_history_missing")
            .await
    })
    .catch_unwind()
    .await;
    database.finish(result).await
}

#[tokio::test]
#[ignore = "requires the disposable local PostgreSQL Compose fixture"]
async fn audit_owner_backup_restores_the_projection_without_duplicate_effects() -> Result<(), Error>
{
    use edgeagent_audit_domain::ReplayOutcome;
    let mut database = Database::new("execution").await?;
    let result = AssertUnwindSafe(async {
        for index in 0..9 {
            database
                .spawn(index, "apply", 1, &format!("audit-backup-{index}"))?
                .success()
                .await?;
        }
        let original = database.audit_frames().await?;
        assert_eq!(original.len(), 10);
        let before = rebuild_account(&original)?;
        let state = before.state();
        assert_eq!(state.revision, 9);
        assert_eq!(state.cash_cents, 23_999);
        assert!(
            state
                .positions
                .iter()
                .any(|position| position.quantity == 1 && position.cost_cents == Some(6_000))
        );
        assert!(state.orders.iter().any(|order| {
            order.status == "cancelled"
                && order.filled == 1
                && order.filled < order.quantity
                && order.reserved_cash_cents == 0
                && order.reserved_units == 0
        }));

        let restored = database.restore_audit_backup().await?;
        assert_eq!(restored, original);
        let mut after = rebuild_account(&restored)?;
        let checkpoint = before.checkpoint()?;
        assert_eq!(after.checkpoint()?, checkpoint);
        assert_eq!(after.lag(9)?, 0);
        let last = restored.last().ok_or("missing restored revision")?.clone();
        assert_eq!(after.apply(last)?, ReplayOutcome::Duplicate);
        assert_eq!(after.checkpoint()?, checkpoint);
        Ok::<_, Error>(())
    })
    .catch_unwind()
    .await;
    database.finish(result).await
}

fn rebuild_account(
    frames: &[edgeagent_contracts::audit::AccountAuditFrame],
) -> Result<edgeagent_audit_domain::AccountProjection, Error> {
    let (genesis, rest) = frames.split_first().ok_or("missing genesis")?;
    let mut projection = edgeagent_audit_domain::AccountProjection::new(genesis.clone(), 10)?;
    for frame in rest {
        projection.apply(frame.clone())?;
    }
    Ok(projection)
}

#[tokio::test]
#[ignore = "requires the disposable local PostgreSQL Compose fixture and Docker"]
async fn audit_backup_recovers_on_a_fresh_instance_with_least_privilege() -> Result<(), Error> {
    use edgeagent_audit_domain::ReplayOutcome;
    let mut database = Database::new("execution").await?;
    let result = AssertUnwindSafe(async {
        for index in 0..9 {
            database
                .spawn(index, "apply", 1, &format!("audit-instance-{index}"))?
                .success()
                .await?;
        }
        let original = database.audit_frames().await?;
        assert_eq!(original.len(), 10);
        let checkpoint = rebuild_account(&original)?.checkpoint()?;
        let restored: Vec<_> = database.restore_audit_on_fresh_instance().await?;
        assert_eq!(restored, original);
        let mut view = rebuild_account(&restored)?;
        let last = restored.last().ok_or("missing restored revision")?.clone();
        assert_eq!(view.checkpoint()?, checkpoint);
        assert_eq!(view.lag(9)?, 0);
        assert_eq!(view.apply(last)?, ReplayOutcome::Duplicate);
        assert_eq!(view.checkpoint()?, checkpoint);
        Ok::<_, Error>(())
    })
    .catch_unwind()
    .await;
    database.finish(result).await
}

#[tokio::test]
#[ignore = "requires isolated EDGEAGENT_POSTGRES_URL"]
async fn audit_owner_export_rebuild_checkpoint_and_reordered_backfill_reconcile()
-> Result<(), Error> {
    use edgeagent_audit_domain::{AccountProjection, ReplayError, ReplayOutcome};
    let mut database = Database::new("execution-settlement-call-itm").await?;
    let result = AssertUnwindSafe(async {
        for index in 0..9 {
            database
                .spawn(index, "apply", 1, &format!("audit-{index}"))?
                .success()
                .await?;
        }
        database.assert_audit_grants().await?;
        assert!(database.audit_page(None, 2, 9).await.is_err());
        assert!(database.audit_page(None, 0, 1).await.is_err());
        assert!(database.audit_page(Some(10), 2, 1).await.is_err());
        let mut cursor = None;
        let mut frames = Vec::new();
        loop {
            let page = database.audit_page(cursor, 2, 1).await?;
            assert_eq!(page.owner_revision, 9);
            if page.frames.is_empty() {
                break;
            }
            cursor = page.frames.last().map(|f| f.state().revision);
            frames.extend(page.frames);
        }
        assert_eq!(frames.len(), 10);
        let genesis = frames.first().ok_or("genesis missing")?.clone();
        let mut view = AccountProjection::new(genesis.clone(), 10)?;
        let last = frames.last().ok_or("last missing")?.clone();
        assert_eq!(view.apply(last.clone()), Err(ReplayError::Gap));
        for frame in frames.iter().skip(1) {
            view.apply(frame.clone())?;
            // Independent continuation restore on every revision, not hidden process state.
            view = AccountProjection::restore(&genesis, &view.checkpoint()?)?;
        }
        let before = view.checkpoint()?;
        for frame in frames.iter().rev() {
            assert_eq!(view.apply(frame.clone())?, ReplayOutcome::Duplicate);
        }
        assert_eq!(view.checkpoint()?, before);
        let mut rebuild = AccountProjection::new(genesis, 10)?;
        for frame in frames.iter().skip(1) {
            rebuild.apply(frame.clone())?;
        }
        assert_eq!(rebuild.checkpoint()?, before);
        let actual = database.settlement_state().await?;
        assert_eq!(view.state().cash_cents, u64::try_from(actual.0)?);
        assert!(
            view.state()
                .positions
                .iter()
                .all(|p| p.quantity == 0 && p.cost_cents == Some(0))
        );
        assert!(
            view.state()
                .orders
                .iter()
                .all(|o| o.reserved_cash_cents == 0 && o.reserved_units == 0)
        );
        assert_eq!(view.state().revision, 9);
        assert_eq!(view.lag(9)?, 0);
        for frame in &frames {
            assert_eq!(
                frame
                    .state()
                    .postings
                    .iter()
                    .map(|n| i128::from(*n))
                    .sum::<i128>(),
                0
            );
            for value in &frame.state().valuations {
                let initial = frames[0]
                    .state()
                    .valuations
                    .iter()
                    .find(|v| v.strategy == value.strategy)
                    .ok_or("valuation missing")?;
                assert_eq!(
                    (value.valued_seconds, value.valued_nanos),
                    (initial.valued_seconds, initial.valued_nanos)
                );
            }
        }
        database.assert_settlement_journals().await?;
        Ok::<_, Error>(())
    })
    .catch_unwind()
    .await;
    database.finish(result).await
}

#[tokio::test]
#[ignore = "requires isolated EDGEAGENT_POSTGRES_URL"]
async fn audit_history_rolls_back_with_worker_death_and_lost_result_replays_once()
-> Result<(), Error> {
    let mut database = Database::new("cash").await?;
    let result = AssertUnwindSafe(async {
        database
            .spawn(0, "rollback", 1, "audit-rollback")?
            .failure("p08_injected_failure")
            .await?;
        assert!(database.audit_page(None, 8, 1).await.is_err());
        database
            .evaluation_refusal(None, 8, 1, "evaluation_history_missing")
            .await?;
        let mut killed = database.spawn(0, "before", 1, "audit-killed")?;
        killed.stage("READY").await?;
        killed.kill().await?;
        assert!(database.audit_page(None, 8, 1).await.is_err());
        let mut lost = database.spawn(0, "after", 1, "audit-lost")?;
        lost.stage("COMMITTED").await?;
        lost.kill().await?;
        let first = database.audit_page(None, 8, 1).await?;
        assert_eq!(first.frames.len(), 2);
        let trace = database.evaluation_page(None, 8, 1).await?;
        assert_eq!(trace.samples.len(), 2);
        database
            .spawn(0, "apply", 1, "audit-semantic-retry")?
            .success()
            .await?;
        assert_eq!(database.audit_page(None, 8, 1).await?.frames, first.frames);
        let replayed = database.evaluation_page(None, 8, 1).await?;
        assert!(
            replayed
                .samples
                .iter()
                .map(|sample| &sample.checkpoint)
                .eq(trace.samples.iter().map(|sample| &sample.checkpoint))
        );
        let before = database.checkpoints().await?;
        database.remove_audit_history().await?;
        database
            .spawn(1, "apply", 1, "audit-missing-history")?
            .failure("audit_history_missing")
            .await?;
        assert_eq!(database.checkpoints().await?, before);
        database.restore_audit_history(&first.frames).await?;
        assert_eq!(database.audit_page(None, 8, 1).await?.frames, first.frames);
        database
            .evaluation_refusal(None, 8, 1, "evaluation_history_missing")
            .await?;
        database
            .spawn(1, "apply", 1, "audit-denied-second")?
            .success()
            .await?;
        let page = database.audit_page(None, 8, 1).await?;
        assert_eq!(page.frames.len(), 3);
        assert_eq!(
            page.frames.last().ok_or("missing view")?.state().cash_cents,
            10_000
        );
        Ok::<_, Error>(())
    })
    .catch_unwind()
    .await;
    database.finish(result).await
}

#[tokio::test]
#[ignore = "requires isolated EDGEAGENT_POSTGRES_URL"]
async fn settlement_payoffs_defer_without_releasing_holds_and_close_once_across_strategies()
-> Result<(), Error> {
    for case in [
        "execution-settlement-call-itm",
        "execution-settlement-call-atm",
        "execution-settlement-call-otm",
        "execution-settlement-put-itm",
        "execution-settlement-put-atm",
        "execution-settlement-put-otm",
        "execution-settlement-fractional",
        "execution-settlement-empty",
    ] {
        let mut database = Database::new(case).await?;
        let result = AssertUnwindSafe(async {
            for index in 0..5 {
                database
                    .spawn(index, "apply", 1, &format!("initial-{index}"))?
                    .success()
                    .await?;
            }
            let empty = case.ends_with("empty");
            let before = if empty {
                (7000, 0, 0, 0, 0, 0)
            } else {
                (23999, 3, 18000, 18003, 0, 0)
            };
            assert_eq!(database.settlement_state().await?, before);
            for (index, status) in [(5, "deferred_missing"), (6, "deferred_not_known")] {
                database
                    .spawn(index, "apply", 1, &format!("defer-{index}"))?
                    .success()
                    .await?;
                let state = database.settlement_state().await?;
                assert_eq!(
                    (state.0, state.1, state.2, state.3, state.4),
                    (before.0, before.1, before.2, before.3, 0)
                );
                let fact = database.settlement_outcome(index as i64 + 1).await?;
                assert_eq!(fact.position().2, status);
                assert!(fact.effects().0.is_empty());
                assert!(fact.effects().1.is_empty());
            }
            database.spawn(7, "apply", 1, "settled")?.success().await?;
            let gross = if case.ends_with("-itm") {
                150000
            } else if case.ends_with("fractional") {
                2
            } else {
                0
            };
            let expected = if empty { 7000 } else { 23999 + gross - 3 };
            assert_eq!(
                database.settlement_state().await?,
                (expected, 0, 0, 0, 1, 3)
            );
            database.assert_settlement_journals().await?;
            let fact = database.settlement_outcome(8).await?;
            assert_eq!(fact.position().2, "settled");
            assert_eq!(fact.effects().1.len(), if empty { 0 } else { 2 });
            let mut totals = [0_i128; 4];
            let mut allocated_gross = 0;
            let mut allocated_fees = 0;
            for allocation in fact.effects().0 {
                let (_, _, g, f, p) = allocation.parts();
                allocated_gross += g;
                allocated_fees += f;
                assert_eq!(p.iter().map(|n| i128::from(*n)).sum::<i128>(), 0);
                for (total, n) in totals.iter_mut().zip(p) {
                    *total += i128::from(n);
                }
            }
            assert_eq!(
                (allocated_gross, allocated_fees),
                if empty { (0, 0) } else { (gross as u64, 3) }
            );
            assert_eq!(totals.iter().sum::<i128>(), 0);
            let checkpoint = database.checkpoints().await?;
            database
                .spawn(7, "apply", 1, "semantic-settlement-retry")?
                .success()
                .await?;
            assert_eq!(database.checkpoints().await?, checkpoint);
            assert_eq!(database.settlement_outcome(8).await?, fact);
            database
                .spawn(8, "apply", 1, "already-settled")?
                .success()
                .await?;
            assert_eq!(
                database.settlement_state().await?,
                (expected, 0, 0, 0, 1, 4)
            );
            assert_eq!(
                database.settlement_outcome(9).await?.position().2,
                "already_settled"
            );
            Ok::<_, Error>(())
        })
        .catch_unwind()
        .await;
        database.finish(result).await?;
    }
    Ok(())
}
#[tokio::test]
#[ignore = "requires isolated EDGEAGENT_POSTGRES_URL"]
async fn settlement_worker_death_and_lost_result_preserve_atomic_journals_and_cash()
-> Result<(), Error> {
    let mut database = Database::new("execution-settlement-call-itm").await?;
    let result = AssertUnwindSafe(async {
        for index in 0..7 {
            database
                .spawn(index, "apply", 1, &format!("initial-{index}"))?
                .success()
                .await?;
        }
        let before = database.settlement_state().await?;
        let checkpoint = database.checkpoints().await?;
        database
            .spawn(7, "rollback", 1, "rolled-back-settlement")?
            .failure("p08_injected_failure")
            .await?;
        assert_eq!(database.settlement_state().await?, before);
        assert_eq!(database.checkpoints().await?, checkpoint);
        let mut killed = database.spawn(7, "before", 1, "killed-settlement")?;
        killed.stage("READY").await?;
        killed.kill().await?;
        assert_eq!(database.settlement_state().await?, before);
        assert_eq!(database.checkpoints().await?, checkpoint);
        let mut lost = database.spawn(7, "after", 1, "lost-settlement-result")?;
        lost.stage("COMMITTED").await?;
        lost.kill().await?;
        assert_eq!(database.settlement_state().await?, (173996, 0, 0, 0, 1, 3));
        let committed = database.checkpoints().await?;
        let fact = database.settlement_outcome(8).await?;
        for id in ["lost-settlement-result", "new-settlement-delivery"] {
            database.spawn(7, "apply", 1, id)?.success().await?;
        }
        assert_eq!(database.checkpoints().await?, committed);
        assert_eq!(database.settlement_outcome(8).await?, fact);
        database.assert_settlement_journals().await?;
        Ok::<_, Error>(())
    })
    .catch_unwind()
    .await;
    database.finish(result).await
}
#[tokio::test]
#[ignore = "requires isolated EDGEAGENT_POSTGRES_URL"]
async fn settlement_competitors_authorization_conflicts_and_tampering_cannot_repay_a_position()
-> Result<(), Error> {
    let mut unfunded = Database::new("execution-settlement-unfunded").await?;
    let result = AssertUnwindSafe(async {
        for index in 0..7 {
            unfunded
                .spawn(index, "apply", 1, &format!("initial-{index}"))?
                .success()
                .await?;
        }
        let before = unfunded.settlement_state().await?;
        let checkpoint = unfunded.checkpoints().await?;
        unfunded
            .spawn(7, "apply", 1, "unfunded-settlement")?
            .failure("settlement_accounting")
            .await?;
        assert_eq!(unfunded.settlement_state().await?, before);
        assert_eq!(unfunded.checkpoints().await?, checkpoint);
        Ok::<_, Error>(())
    })
    .catch_unwind()
    .await;
    unfunded.finish(result).await?;
    let mut database = Database::new("execution-settlement-call-itm").await?;
    let result = AssertUnwindSafe(async {
        for index in 0..7 {
            database
                .spawn(index, "apply", 1, &format!("initial-{index}"))?
                .success()
                .await?;
        }
        let before = database.settlement_state().await?;
        database
            .spawn(7, "apply", 2, "unauthorized-settlement")?
            .failure("settlement_unauthorized")
            .await?;
        database
            .spawn(8, "apply", 1, "settlement-gap")?
            .failure("settlement_input_gap")
            .await?;
        assert_eq!(database.settlement_state().await?, before);
        let mut first = database.spawn(7, "before", 1, "first-settlement")?;
        first.stage("READY").await?;
        let mut second = database.spawn(7, "apply", 1, "competing-settlement")?;
        database.wait_for_root_lock(&second.application).await?;
        first.release().await?;
        first.success().await?;
        second.success().await?;
        assert_eq!(database.settlement_state().await?, (173996, 0, 0, 0, 1, 3));
        let checkpoint = database.checkpoints().await?;
        database
            .spawn_conflict(7)?
            .failure("settlement_identity")
            .await?;
        database
            .spawn(3, "apply", 1, "old-fill-after-settlement")?
            .success()
            .await?;
        assert_eq!(database.settlement_state().await?, (173996, 0, 0, 0, 1, 3));
        assert_eq!(database.checkpoints().await?, checkpoint);
        database.tamper_settlement().await?;
        database
            .spawn(7, "apply", 1, "tampered-plan")?
            .failure("settlement_configuration")
            .await?;
        assert_eq!(database.settlement_state().await?, (173996, 0, 0, 0, 1, 3));
        Ok::<_, Error>(())
    })
    .catch_unwind()
    .await;
    database.finish(result).await
}

#[tokio::test]
#[ignore = "requires isolated EDGEAGENT_POSTGRES_URL"]
async fn execution_fill_accounting_and_shared_liquidity_hold_across_products() -> Result<(), Error>
{
    for case in [
        "execution",
        "execution-sell",
        "execution-options",
        "execution-full",
        "execution-denied",
    ] {
        let mut database = Database::new(case).await?;
        let result = AssertUnwindSafe(async {
            for index in 0..=8 {
                database
                    .spawn(index, "apply", 1, &format!("step-{index}"))?
                    .success()
                    .await?;
            }
            let expected = if case == "execution-denied" {
                (7_000, 0, 0, 0, 7, 0)
            } else if case == "execution-sell" {
                (35_999, 4, 20_000, 1, 7, 1)
            } else {
                (23_999, 1, 6_000, 1, 7, 1)
            };
            assert_eq!(database.execution_state().await?, expected);
            database.assert_counts(2, 0, 9, 9).await?;
            if matches!(case, "execution-full" | "execution-denied") {
                let fact = edgeagent_contracts::MessageEnvelope::from_json(
                    &database.execution_outcome(7).await?,
                )?;
                let decision: edgeagent_contracts::execution::ExecutionDecision = fact.payload()?;
                assert_eq!(decision.effect(), ("already_terminal", 0));
                assert_eq!(decision.postings(), [0; 4]);
                assert_eq!(
                    decision.position().2,
                    if case == "execution-full" { 4 } else { 1 }
                );
            }
            database
                .assert_ledger_and_valuation(if case == "execution-sell" { -1000 } else { 0 })
                .await?;
            let at_end = database.checkpoints().await?;
            let original = database.execution_outcome(4).await?;
            database
                .spawn(3, "apply", 1, "new-delivery-of-old-fill")?
                .success()
                .await?;
            assert_eq!(database.execution_outcome(4).await?, original);
            assert_eq!(database.checkpoints().await?, at_end);
            database
                .spawn_conflict(3)?
                .failure("execution_identity")
                .await?;
            database
                .tamper_execution_artifact(case == "execution")
                .await?;
            database
                .spawn(3, "apply", 1, "corrupt-retained-configuration")?
                .failure("execution_configuration")
                .await?;
            assert_eq!(database.execution_state().await?, expected);
            assert_eq!(database.checkpoints().await?, at_end);
            Ok::<_, Error>(())
        })
        .catch_unwind()
        .await;
        database.finish(result).await?;
    }
    Ok(())
}
#[tokio::test]
#[ignore = "requires isolated EDGEAGENT_POSTGRES_URL"]
async fn execution_crash_rollback_and_lost_ack_retain_one_fill() -> Result<(), Error> {
    let mut database = Database::new("execution").await?;
    let result = AssertUnwindSafe(async {
        for index in 0..=2 {
            database
                .spawn(index, "apply", 1, &format!("initial-{index}"))?
                .success()
                .await?;
        }
        let before = database.execution_state().await?;
        let checkpoint = database.checkpoints().await?;
        database
            .spawn(3, "rollback", 1, "rolled-back-fill")?
            .failure("p08_injected_failure")
            .await?;
        assert_eq!(database.execution_state().await?, before);
        assert_eq!(database.checkpoints().await?, checkpoint);
        let mut killed = database.spawn(3, "before", 1, "killed-fill")?;
        killed.stage("READY").await?;
        killed.kill().await?;
        assert_eq!(database.execution_state().await?, before);
        let mut lost_ack = database.spawn(3, "after", 1, "committed-no-ack")?;
        lost_ack.stage("COMMITTED").await?;
        lost_ack.kill().await?;
        assert_eq!(
            database.execution_state().await?,
            (23_999, 1, 6_000, 1, 2, 1)
        );
        let committed = database.checkpoints().await?;
        let fact = database.execution_outcome(4).await?;
        database
            .spawn(3, "apply", 1, "committed-no-ack")?
            .success()
            .await?;
        database
            .spawn(3, "apply", 1, "semantic-fill-retry")?
            .success()
            .await?;
        assert_eq!(database.checkpoints().await?, committed);
        assert_eq!(database.execution_outcome(4).await?, fact);
        database
            .spawn(4, "apply", 1, "durable-pending-cancel")?
            .success()
            .await?;
        let pending = database.checkpoints().await?;
        let mut cancel = database.spawn(7, "before", 1, "early-missing-predecessor")?;
        cancel.failure("execution_input_gap").await?;
        assert_eq!(database.checkpoints().await?, pending);
        for index in 5..=8 {
            database
                .spawn(index, "apply", 1, &format!("restart-{index}"))?
                .success()
                .await?;
        }
        database.assert_reserved(0, 0).await?;
        database.assert_ledger_and_valuation(0).await?;
        Ok::<_, Error>(())
    })
    .catch_unwind()
    .await;
    database.finish(result).await
}
#[tokio::test]
#[ignore = "requires isolated EDGEAGENT_POSTGRES_URL"]
async fn execution_competing_workers_serialize_without_reusing_liquidity() -> Result<(), Error> {
    let mut database = Database::new("execution").await?;
    let result = AssertUnwindSafe(async {
        for index in 0..=2 {
            database
                .spawn(index, "apply", 1, &format!("initial-{index}"))?
                .success()
                .await?;
        }
        let mut first = database.spawn(3, "before", 1, "winner")?;
        first.stage("READY").await?;
        let mut second = database.spawn(3, "apply", 1, "competing-same-fill")?;
        database.wait_for_root_lock(&second.application).await?;
        first.release().await?;
        first.success().await?;
        second.success().await?;
        assert_eq!(
            database.execution_state().await?,
            (23_999, 1, 6_000, 1, 2, 1)
        );
        let snapshot = database.execution_state().await?;
        database
            .spawn(4, "apply", 2, "unauthorized-next")?
            .failure("execution_unauthorized")
            .await?;
        assert_eq!(database.execution_state().await?, snapshot);
        for index in 4..=6 {
            database
                .spawn(index, "apply", 1, &format!("competing-strategy-{index}"))?
                .success()
                .await?;
        }
        assert_eq!(
            database.execution_state().await?,
            (23_999, 1, 6_000, 1, 5, 1)
        );
        database.assert_reserved(18_003, 0).await?;
        Ok::<_, Error>(())
    })
    .catch_unwind()
    .await;
    database.finish(result).await
}

#[tokio::test]
#[ignore = "requires isolated EDGEAGENT_POSTGRES_URL"]
async fn competing_processes_cannot_overspend_cash_inventory_or_option_contracts()
-> Result<(), Error> {
    for case in ["cash", "inventory", "options"] {
        let mut database = Database::new(case).await?;
        let result = AssertUnwindSafe(async {
            let mut first = database.spawn(0, "before", 1, "first")?;
            first.stage("READY").await?;
            let mut second = database.spawn(1, "apply", 1, "second")?;
            database.wait_for_root_lock(&second.application).await?;
            first.release().await?;
            first.success().await?;
            second.success().await?;
            database.assert_counts(2, 1, 2, 2).await?;
            let expected = if case == "inventory" {
                AdmissionStatus::InsufficientInventory
            } else {
                AdmissionStatus::InsufficientCash
            };
            assert_eq!(database.outcome(1).await?.decision(), (2, expected));
            database
                .assert_reserved(
                    if case == "inventory" { 0 } else { 6000 },
                    if case == "inventory" { 4 } else { 0 },
                )
                .await?;
            Ok::<_, Error>(())
        })
        .catch_unwind()
        .await;
        database.finish(result).await?;
    }
    Ok(())
}

#[tokio::test]
#[ignore = "requires isolated EDGEAGENT_POSTGRES_URL"]
async fn rollback_process_crash_restart_and_lost_ack_preserve_one_effect() -> Result<(), Error> {
    let mut database = Database::new("cash").await?;
    let result = AssertUnwindSafe(async {
        let original = database.checkpoints().await?;
        database
            .spawn(1, "apply", 1, "advance-account")?
            .failure("admission_input_gap")
            .await?;
        let mut failed = database.spawn(0, "rollback", 1, "failed")?;
        failed.failure("p08_injected_failure").await?;
        database.assert_counts(0, 0, 0, 0).await?;
        assert_eq!(database.checkpoints().await?, original);
        let mut crashed = database.spawn(0, "before", 1, "crashed")?;
        crashed.stage("READY").await?;
        crashed.kill().await?;
        database.assert_counts(0, 0, 0, 0).await?;
        assert_eq!(database.checkpoints().await?, original);
        let mut committed = database.spawn(0, "after", 1, "lost-ack")?;
        committed.stage("COMMITTED").await?;
        committed.kill().await?;
        database.assert_counts(1, 1, 1, 1).await?;
        let retained = database.outcome_bytes(0).await?;
        let mut redelivered = database.spawn(0, "apply", 1, "lost-ack")?;
        redelivered.success().await?;
        database.assert_counts(1, 1, 1, 1).await?;
        // A completed order still resolves after a different input advances the
        // root and consumes the remaining canonical slot (denied for cash here).
        database
            .spawn(1, "apply", 1, "advance-account")?
            .success()
            .await?;
        database.assert_counts(2, 1, 2, 2).await?;
        let checkpoint = database.checkpoints().await?;
        let mut semantic = database.spawn(0, "apply", 1, "new-transport-id")?;
        semantic.success().await?;
        database.assert_counts(2, 1, 2, 3).await?;
        assert_eq!(database.outcome_bytes(0).await?, retained);
        assert_eq!(database.checkpoints().await?, checkpoint);
        let mut conflict = database.spawn_conflict(0)?;
        conflict.failure("admission_identity").await?;
        database.assert_counts(2, 1, 2, 3).await?;
        Ok::<_, Error>(())
    })
    .catch_unwind()
    .await;
    database.finish(result).await
}

#[tokio::test]
#[ignore = "requires isolated EDGEAGENT_POSTGRES_URL"]
async fn aggregate_strategy_risk_and_breach_latches_survive_new_workers() -> Result<(), Error> {
    for case in ["account-risk", "strategy-risk", "valuation-stale"] {
        let mut database = Database::new(case).await?;
        let result = AssertUnwindSafe(async {
            database
                .spawn(0, "apply", 1, "risk-first")?
                .success()
                .await?;
            if case == "valuation-stale" {
                database.refresh_valuations().await?;
            }
            database
                .spawn(1, "apply", 1, "risk-second")?
                .success()
                .await?;
            let first = database.outcome(0).await?;
            let second = database.outcome(1).await?;
            let page = database.audit_page(None, 8, 1).await?;
            let latest = page.frames.last().ok_or("missing risk audit")?.state();
            assert_eq!(latest.revision, 2);
            assert_eq!(
                latest.risk_checkpoint,
                edgeagent_simulation_postgres::hex(&database.checkpoints().await?.2)
            );
            if case == "valuation-stale" {
                assert_eq!(latest.risk_breach.as_deref(), Some("stale_valuation"));
            }
            match case {
                "account-risk" => {
                    assert_eq!(first.decision().1, AdmissionStatus::Admitted);
                    assert_eq!(second.decision().1, AdmissionStatus::RiskDenied);
                }
                "strategy-risk" => {
                    assert_eq!(first.decision().1, AdmissionStatus::RiskDenied);
                    assert_eq!(second.decision().1, AdmissionStatus::Admitted);
                }
                _ => {
                    assert_eq!(first.decision().1, AdmissionStatus::RiskDenied);
                    assert_eq!(second.decision().1, AdmissionStatus::RiskDenied);
                }
            }
            database
                .assert_counts(2, if case == "valuation-stale" { 0 } else { 1 }, 2, 2)
                .await?;
            Ok::<_, Error>(())
        })
        .catch_unwind()
        .await;
        database.finish(result).await?;
    }
    Ok(())
}

#[tokio::test]
#[ignore = "requires isolated EDGEAGENT_POSTGRES_URL"]
async fn unauthorized_gapped_stale_and_tampered_quotes_leave_no_financial_state()
-> Result<(), Error> {
    for case in ["cash", "stale"] {
        let mut database = Database::new(case).await?;
        let result = AssertUnwindSafe(async {
            let original = database.checkpoints().await?;
            database
                .spawn(0, "apply", 2, "unauthorized")?
                .failure("admission_unauthorized")
                .await?;
            database
                .spawn(1, "apply", 1, "gap")?
                .failure("admission_input_gap")
                .await?;
            if case == "stale" {
                database
                    .spawn(0, "apply", 1, "expired")?
                    .failure("admission_quote_stale")
                    .await?;
            } else {
                database.tamper_quote().await?;
                database
                    .spawn(0, "apply", 1, "tampered")?
                    .failure("admission_quote_identity")
                    .await?;
            }
            database.assert_counts(0, 0, 0, 0).await?;
            assert_eq!(database.checkpoints().await?, original);
            Ok::<_, Error>(())
        })
        .catch_unwind()
        .await;
        database.finish(result).await?;
    }
    Ok(())
}
