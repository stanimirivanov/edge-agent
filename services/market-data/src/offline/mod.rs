//! Finite, local-infrastructure, invented-data worker. Vendor activation is absent.
mod bootstrap;
mod browser_outcome;
mod config;
mod fixture;
mod handling;
mod model_disclosure;
mod policy;
mod research;
use handling::handle;
#[cfg(test)]
mod tests;
use edgeagent_contracts::{MessageEnvelope, evidence::*};
use edgeagent_market_data_application::*;
use edgeagent_market_data_domain::UtcInstant;
use edgeagent_market_data_object_store::ImmutableEvidenceStore;
use edgeagent_market_data_postgres::PostgresAcquisitionLedger;
use edgeagent_messaging::{DeliveryDisposition, MessageConsumer, MessageDelivery, RetryDelay};
use edgeagent_messaging_nats::JetStreamConsumer;
use fixture::Job;
use policy::{Access, Cleanup};
use std::{
    collections::BTreeSet,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};
type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

fn now() -> Result<UtcInstant> {
    let ms = i64::try_from(SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis())?;
    Ok(UtcInstant::from_unix_millis(ms)?)
}

pub(super) fn run(args: &[String]) -> std::process::ExitCode {
    let result = (|| -> Result {
        // Mode admission precedes infrastructure/credential lookup.
        let config = config::Config::read(args)?;
        let _owner = config.lock()?;
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()?;
        let result = runtime.block_on(execute(&config));
        runtime.shutdown_timeout(Duration::from_secs(15));
        result
    })();
    match result {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            if let Some(error) = error.downcast_ref::<config::ConfigError>() {
                eprintln!("{error}");
            } else {
                // Never format SQL, filesystem, broker or provider source chains.
                let mut cause = Some(error.as_ref() as &(dyn std::error::Error + 'static));
                while let Some(current) = cause {
                    if let Some(policy) = current.downcast_ref::<BudgetError>() {
                        eprintln!("failure_policy={:?}", policy.kind());
                    }
                    if let Some(sqlx::Error::Database(database)) =
                        current.downcast_ref::<sqlx::Error>()
                        && let Some(code) = database.code().filter(|code| {
                            code.len() == 5 && code.bytes().all(|v| v.is_ascii_alphanumeric())
                        })
                    {
                        eprintln!("failure_sqlstate={code}");
                    }
                    cause = current.source();
                }
                eprintln!(
                    "offline worker failed closed: dependency, policy or confirmation failure"
                );
            }
            if args.first().is_some_and(|a| {
                matches!(
                    a.as_str(),
                    "offline-research-read"
                        | "offline-research-policy-read"
                        | "offline-explanation-authorize"
                        | "offline-explanation-permit"
                        | "offline-model-disclosure-permit"
                        | "offline-browser-outcome-permit"
                )
            }) {
                let mut cause = Some(error.as_ref() as &(dyn std::error::Error + 'static));
                while let Some(e) = cause {
                    if e.downcast_ref::<BudgetError>()
                        .is_some_and(|e| e.kind() == BudgetErrorKind::Denied)
                        || e.downcast_ref::<EvidenceStorageError>().is_some_and(|e| {
                            e.kind() == EvidenceStorageErrorKind::Denied
                                || (matches!(
                                    args[0].as_str(),
                                    "offline-explanation-authorize"
                                        | "offline-explanation-permit"
                                        | "offline-model-disclosure-permit"
                                        | "offline-browser-outcome-permit"
                                ) && e.kind() == EvidenceStorageErrorKind::Expired)
                        })
                        || matches!(
                            e.downcast_ref::<sqlx::Error>(),
                            Some(sqlx::Error::RowNotFound)
                        )
                    {
                        return std::process::ExitCode::from(77);
                    }
                    if e.downcast_ref::<BudgetError>()
                        .is_some_and(|e| e.kind() == BudgetErrorKind::Storage)
                        || e.downcast_ref::<EvidenceStorageError>().is_some_and(|e| {
                            e.kind() == EvidenceStorageErrorKind::Backend
                                || (matches!(
                                    args[0].as_str(),
                                    "offline-explanation-authorize"
                                        | "offline-explanation-permit"
                                        | "offline-model-disclosure-permit"
                                        | "offline-browser-outcome-permit"
                                ) && matches!(
                                    e.kind(),
                                    EvidenceStorageErrorKind::NotFound
                                        | EvidenceStorageErrorKind::Deadline
                                ))
                        })
                        || e.downcast_ref::<sqlx::Error>().is_some()
                        || e.downcast_ref::<std::io::Error>().is_some()
                    {
                        return std::process::ExitCode::from(75);
                    }
                    cause = e.source();
                }
                return std::process::ExitCode::from(65);
            }
            std::process::ExitCode::from(2)
        }
    }
}

async fn execute(config: &config::Config) -> Result {
    let schema = config.schema()?;
    let options: sqlx::postgres::PgConnectOptions = config.database.parse()?;
    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(4)
        .acquire_timeout(Duration::from_secs(5))
        .connect_with(options.options([
            ("search_path", schema.as_str()),
            ("statement_timeout", "5000"),
            ("lock_timeout", "1000"),
        ]))
        .await?;
    let result: Result = async {
        if config.command == "offline-init" {
            return tokio::time::timeout(Duration::from_secs(60), bootstrap::initialize(config, &pool, &schema)).await?;
        }
        let ledger = PostgresAcquisitionLedger::new(pool.clone());
        if config.command == "offline-seed" {
            let job = Job::with_recipe(config.request.ok_or("missing invented request")?, now()?.unix_millis(), config.recipe)?;
            let cancel = Cancellation::default();
            let authorized = job.catalogs().admit(job.record.request(), now()?, &cancel)?;
            ledger.admit(&job.record, &authorized).await?;
            // Reference-only command data, not a gateway identity or a publication claim.
            println!("{}", serde_json::to_string(job.record.command())?);
            return Ok(());
        }
        let bridge = edgeagent_market_data_postgres::PostgresResearchEvidence::new(pool.clone());
        if config.command == "offline-explanation-review" {
            use std::io::Read as _;
            let mut bytes = Vec::new();
            std::io::stdin().take(1025).read_to_end(&mut bytes)?;
            let review = edgeagent_market_data_postgres::ExplanationServingReview::decode(&bytes)?;
            let id = EvidenceId::new(&format!("{:032x}", config.request.ok_or("missing acquisition")?))?;
            bridge.review_explanation_serving(&id, &review).await?;
            return Ok(());
        }
        let backend = object_store::local::LocalFileSystem::new_with_prefix(config.root.join("objects"))?;
        let storage = ImmutableEvidenceStore::new(Arc::new(backend), Duration::from_secs(15))?;
        if matches!(config.command.as_str(), "offline-browser-outcome-review" | "offline-browser-outcome-permit") {
            return browser_outcome::execute(config,&bridge,&ledger,&storage).await;
        }
        if matches!(config.command.as_str(), "offline-model-disclosure-review" | "offline-model-disclosure-permit") {
            return model_disclosure::execute(config,&bridge,&ledger,&storage).await;
        }
        let mut confirmed = config.confirmed.clone();
        if matches!(config.command.as_str(),"offline-research-read" | "offline-research-policy-read" | "offline-explanation-authorize" | "offline-explanation-permit") {
            use std::io::{Read as _,Write as _};
            let mut bytes=Vec::new();std::io::stdin().take(262_145).read_to_end(&mut bytes)?;
            let event=MessageEnvelope::from_json(&bytes)?;
            let outcome=edgeagent_contracts::research_acquisition::ResearchEvidence::from_envelope(&event)?;
            if outcome.request().scope!=std::env::var("EDGEAGENT_OFFLINE_RESEARCH_SCOPE")? {return Err(BudgetError::new(BudgetErrorKind::Denied).into());}
            let retained=bridge.export(&event).await?;
            if Some(retained.admission.request().id.get())!=config.request {return Err(BudgetError::new(BudgetErrorKind::Denied).into());}
            let job=Job::restore(&retained.admission)?;
            let access=Access{job:&job,captured:now()?};
            let edgeagent_contracts::research_acquisition::ResearchEvidence::Ready{decision,..}=&outcome else {return Err(BudgetError::new(BudgetErrorKind::Denied).into());};
            let EvidenceOutcome::Ready{object}=&decision.outcome else {return Err(BudgetError::new(BudgetErrorKind::Invalid).into());};
            let managed=RetainedEvidenceStorage::new(&storage,&ledger);
            let artifact=managed.get(object,&access).await?;
            if matches!(config.command.as_str(), "offline-explanation-authorize" | "offline-explanation-permit") {
                let audience = config.serving_audience.as_ref().ok_or("missing serving audience")?;
                let permit=bridge.explanation_serving_permit(&event, &retained.admission, audience, &access).await?;
                if config.command == "offline-explanation-permit" { serde_json::to_writer(std::io::stdout(), &permit)?; }
                return Ok(());
            }
            if config.command=="offline-research-policy-read" {
                use edgeagent_contracts::policy_evidence::{PolicyEvidence,EventCoverage};
                let events=if Job::with_recipe(job.record.request().id.get(),job.record.request().admitted_at.unix_millis(),fixture::Recipe::PolicyHistory)?.record==job.record {
                    EventCoverage::SyntheticComplete { revision:DailyEvidenceArtifact::hash(include_bytes!("../../fixtures/offline-policy-history-v1/events.json")),known_at_ms:job.record.request().admitted_at.unix_millis(),interval:[artifact.data().bars.first().ok_or("missing daily history")?.bucket[0].seconds.checked_mul(1000).ok_or("invalid coverage start")?,object.delete_by.seconds.checked_mul(1000).ok_or("invalid retention time")?],events:vec![] }
                } else {EventCoverage::Unknown};
                let companion=PolicyEvidence::V1 {request:outcome.request().clone(),daily:Box::new(artifact),events};
                std::io::stdout().write_all(&companion.bytes()?)?;
            } else {std::io::stdout().write_all(artifact.bytes())?;}
            return Ok(());
        }
        if config.command == "offline-research-once" {
            use std::io::Read as _;
            let mut bytes=Vec::new();
            std::io::stdin().take(262_145).read_to_end(&mut bytes)?;
            let envelope=MessageEnvelope::from_json(&bytes)?;
            let event=research::fulfil(pool.clone(), &ledger, &storage, &envelope,
                config.request.ok_or("missing owner acquisition")?,
                &std::env::var("EDGEAGENT_OFFLINE_RESEARCH_SCOPE")?, &Cancellation::default()).await?;
            println!("{}",String::from_utf8(event.to_json()?)?);
            return Ok(());
        }
        if config.command == "offline-maintain" {
            maintenance(&ledger, &storage, &confirmed).await?;
            return Ok(());
        }
        let client = tokio::time::timeout(Duration::from_secs(5), async_nats::connect(config.broker.as_deref().ok_or("missing broker")?)).await??;
        let context = async_nats::jetstream::new(client.clone());
        if config.command == "offline-relay" {
            let mut connection = pool.acquire().await?;
            let mut store = edgeagent_outbox_postgres::PostgresOutboxRelay::new(&mut connection);
            let publisher = edgeagent_messaging_nats::JetStreamPublisher::from_context(context);
            let policy = edgeagent_outbox_relay::RelayPolicy::new("offline-market-data",
                edgeagent_messaging::LeaseDuration::new(Duration::from_secs(30))?,
                edgeagent_outbox_relay::MaxAttempts::new(3)?,
                edgeagent_outbox_relay::RetryBackoff::new(Duration::from_secs(1), Duration::from_secs(60))?)?;
            let registry = edgeagent_contracts::research_acquisition::registry()?;
            for _ in 0..config.messages {
                let outcome = tokio::time::timeout(Duration::from_secs(15), edgeagent_outbox_relay::relay_once(&mut store, &registry, &publisher, &policy)).await??;
                if matches!(outcome, edgeagent_outbox_relay::RelayOutcome::Idle) { break; }
                println!("relay_progress=1");
            }
            tokio::time::timeout(Duration::from_secs(5), client.drain()).await??;
            return Ok(());
        }
        let stream = context.get_stream(config.stream.as_deref().ok_or("missing stream")?).await?;
        let consumer: async_nats::jetstream::consumer::PullConsumer = stream.get_consumer(config.consumer.as_deref().ok_or("missing consumer")?).await?;
        let c = &consumer.cached_info().config;
        let request_subject = if config.command == "offline-research-worker" {
            edgeagent_contracts::research_acquisition::REQUEST.subject()?
        } else { DEFINITIONS[0].subject()? };
        if c.filter_subject != request_subject || !c.filter_subjects.is_empty()
            || c.ack_wait < Duration::from_secs(30) || !(1..=3).contains(&c.max_deliver)
            || !(1..=32).contains(&c.max_ack_pending) {
            return Err("incompatible offline consumer bounds".into());
        }
        let mut consumer = JetStreamConsumer::new(consumer).await?;
        // Missing tables, incompatible migrations or denial storage stop readiness.
        ledger.retire_due_evidence(16).await?;
        println!("readiness=ready\nprovider=synthetic-daily-v1");
        let cancel = Cancellation::default();
        let stop = stop_signal();
        tokio::pin!(stop);
        let mut handled = 0_u8;
        for _ in 0..config.messages {
            let delivery = tokio::select! {
                signal = &mut stop => { signal?; cancel.cancel(); break; },
                result = tokio::time::timeout(Duration::from_secs(30), consumer.receive()) => result??,
            };
            {
            let work = tokio::time::timeout(Duration::from_secs(300), async {
                if config.command == "offline-research-worker" {
                    research::handle(&pool,&ledger,&storage,delivery,
                        config.request.ok_or("missing owner acquisition")?,
                        &std::env::var("EDGEAGENT_OFFLINE_RESEARCH_SCOPE")?,&cancel).await
                } else { handle(&pool, &ledger, &storage, delivery, &cancel, &mut confirmed).await }
            });
            tokio::pin!(work);
            tokio::select! {
                result = &mut work => result??,
                signal = &mut stop => {
                    signal?;
                    cancel.cancel();
                    tokio::time::timeout(Duration::from_secs(15), &mut work).await???;
                }
            }
            }
            handled += 1;
            maintenance(&ledger, &storage, &confirmed).await?;
            if cancel.is_cancelled() { break; }
        }
        tokio::time::timeout(Duration::from_secs(5), client.drain()).await??;
        println!("readiness=stopped\nhandled={handled}");
        Ok(())
    }.await;
    tokio::time::timeout(Duration::from_secs(5), pool.close()).await?;
    result
}

async fn stop_signal() -> Result {
    #[cfg(unix)]
    {
        let mut terminate =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
        tokio::select! { result = tokio::signal::ctrl_c() => result?, _ = terminate.recv() => () }
    }
    Ok(())
}

async fn maintenance(
    ledger: &PostgresAcquisitionLedger,
    storage: &ImmutableEvidenceStore,
    confirmed: &BTreeSet<EvidenceId>,
) -> Result {
    let retired = ledger.retire_due_evidence(16).await?;
    let owner = Cleanup { confirmed };
    match cleanup_evidence(ledger, storage, &owner, 16).await {
        Ok(deleted) => println!("retired={retired}\ncleanup_confirmed={deleted}"),
        Err(error) if error.kind() == BudgetErrorKind::Denied => {
            println!("retired={retired}\ncleanup_waiting_for_owner=1")
        }
        Err(error) => return Err(error.into()),
    }
    Ok(())
}
