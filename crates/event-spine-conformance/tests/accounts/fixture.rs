//! Isolated, owned database and real process fixtures. Financial data is synthetic.
use edgeagent_contracts::audit::AccountAuditFrame;
use edgeagent_contracts::{MessageEnvelope, simulation::OrderAdmission};
use edgeagent_event_spine_conformance::accounts::Scenario;
use edgeagent_inbox_postgres::PostgresInbox;
use edgeagent_outbox_postgres::PostgresOutbox;
use futures_util::FutureExt;
use sqlx::{Connection, Executor, PgConnection, Row, postgres::PgConnectOptions};
use std::{
    ffi::OsStr,
    process::Stdio,
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, ChildStdout, Command},
};
#[path = "upgrade.rs"]
mod upgrade;
#[path = "versions.rs"]
mod versions;
pub type Error = Box<dyn std::error::Error + Send + Sync>;
static NEXT: AtomicU64 = AtomicU64::new(1);
pub struct Database {
    connection: PgConnection,
    schema: String,
    role: String,
    url: String,
    case: String,
    next: u64,
    projector_schemas: Vec<String>,
    successor_role: Option<String>,
}
pub struct Worker {
    pub application: String,
    child: Child,
    input: Option<ChildStdin>,
    output: BufReader<ChildStdout>,
}
impl Database {
    pub async fn new(case: &str) -> Result<Self, Error> {
        Self::new_with_schema(case, edgeagent_simulation_postgres::MIGRATION_SQL).await
    }

    async fn new_with_schema(case: &str, migrations: &'static str) -> Result<Self, Error> {
        let url = std::env::var("EDGEAGENT_POSTGRES_URL")?;
        if url != "postgresql://edgeagent:edgeagent-local-postgres@127.0.0.1:5432/edgeagent" {
            return Err(
                "account proof requires the documented disposable local PostgreSQL fixture".into(),
            );
        }
        let schema = format!(
            "p08_{}_{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let role = format!("{schema}_worker");
        let options: PgConnectOptions = url.parse()?;
        let mut connection = PgConnection::connect_with(&options).await?;
        ddl(&mut connection, format!("CREATE SCHEMA {schema}")).await?;
        ddl(&mut connection, format!("SET search_path TO {schema}")).await?;
        let mut database = Self {
            connection,
            schema,
            role,
            url,
            case: case.into(),
            next: 0,
            projector_schemas: Vec::new(),
            successor_role: None,
        };
        let setup = database.initialize(migrations).await;
        if let Err(error) = setup {
            let _ = database.cleanup().await;
            return Err(error);
        }
        Ok(database)
    }
    async fn initialize(&mut self, migrations: &'static str) -> Result<(), Error> {
        for migration in PostgresOutbox::MIGRATIONS
            .iter()
            .chain(PostgresInbox::MIGRATIONS.iter())
        {
            sqlx::raw_sql(*migration)
                .execute(&mut self.connection)
                .await?;
        }
        sqlx::raw_sql(migrations)
            .execute(&mut self.connection)
            .await?;
        let mut initializer = self.command(
            env!("CARGO_BIN_EXE_account-worker").as_ref(),
            0,
            "initialize",
            1,
            "initialize",
            None,
        )?;
        initializer.success().await?;
        // Runtime cannot create schema, provision grants, edit quotes or mint cash.
        ddl(
            &mut self.connection,
            format!(
                "CREATE ROLE {} LOGIN PASSWORD 'p08-public-fixture-only'",
                self.role
            ),
        )
        .await?;
        ddl(
            &mut self.connection,
            format!("GRANT USAGE ON SCHEMA {} TO {}", self.schema, self.role),
        )
        .await?;
        ddl(
            &mut self.connection,
            format!(
                "GRANT SELECT ON ALL TABLES IN SCHEMA {} TO {}",
                self.schema, self.role
            ),
        )
        .await?;
        // Admission is append-only. Relay/replay and provisioning capabilities
        // are not granted to this worker.
        ddl(
            &mut self.connection,
            format!(
                "GRANT INSERT ON edgeagent_message_inbox, edgeagent_message_outbox, simulation_order, simulation_reservation, simulation_account_audit TO {}",
                self.role
            ),
        )
        .await?;
        ddl(&mut self.connection,format!("GRANT UPDATE(revision,input_revision,risk_checkpoint,run_checkpoint) ON simulation_account TO {}",self.role)).await?;
        if self.case.starts_with("execution") {
            if self.case.starts_with("execution-settlement") {
                ddl(&mut self.connection,format!("GRANT INSERT ON simulation_settlement_receipt,simulation_settled_instrument TO {}",self.role)).await?;
            }
            ddl(
                &mut self.connection,
                format!(
                    "GRANT INSERT ON simulation_execution_order,simulation_liquidity TO {}",
                    self.role
                ),
            )
            .await?;
            ddl(&mut self.connection,format!("GRANT UPDATE(journal,exact_cents,filled_units,gross_cents,fees_cents) ON simulation_execution_order TO {}",self.role)).await?;
            ddl(
                &mut self.connection,
                format!(
                    "GRANT UPDATE(consumed) ON simulation_liquidity TO {}",
                    self.role
                ),
            )
            .await?;
            ddl(
                &mut self.connection,
                format!(
                    "GRANT INSERT ON simulation_execution_receipt TO {}",
                    self.role
                ),
            )
            .await?;
            ddl(
                &mut self.connection,
                format!(
                    "GRANT UPDATE(cash_cents) ON simulation_account TO {}",
                    self.role
                ),
            )
            .await?;
            ddl(
                &mut self.connection,
                format!(
                    "GRANT UPDATE(cash_cents,quantity),DELETE ON simulation_reservation TO {}",
                    self.role
                ),
            )
            .await?;
            ddl(
                &mut self.connection,
                format!(
                    "GRANT UPDATE(quantity) ON simulation_inventory TO {}",
                    self.role
                ),
            )
            .await?;
            ddl(
                &mut self.connection,
                format!(
                    "GRANT UPDATE(cost_cents) ON simulation_position_cost TO {}",
                    self.role
                ),
            )
            .await?;
            ddl(
                &mut self.connection,
                format!(
                    "GRANT UPDATE(gross_cents,loss_cents) ON simulation_valuation TO {}",
                    self.role
                ),
            )
            .await?;
        }
        Ok(())
    }
    fn command(
        &mut self,
        binary: &OsStr,
        index: usize,
        mode: &str,
        principal: u128,
        id: &str,
        role: Option<String>,
    ) -> Result<Worker, Error> {
        self.next += 1;
        let application = format!("{}_{}", self.schema, self.next);
        let mut command = Command::new(binary);
        command
            .args([&self.case, &index.to_string(), mode, &principal.to_string()])
            .env("EDGEAGENT_POSTGRES_URL", &self.url)
            .env("P08_SCHEMA", &self.schema)
            .env("P08_APPLICATION", &application)
            .env("P08_MESSAGE_ID", id)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true);
        if let Some(role) = role {
            command.env("P08_ROLE", role);
        }
        let mut child = command.spawn()?;
        let input = child.stdin.take();
        let output = BufReader::new(child.stdout.take().ok_or("worker stdout unavailable")?);
        Ok(Worker {
            application,
            child,
            input,
            output,
        })
    }
    pub fn spawn(
        &mut self,
        index: usize,
        mode: &str,
        principal: u128,
        id: &str,
    ) -> Result<Worker, Error> {
        self.command(
            env!("CARGO_BIN_EXE_account-worker").as_ref(),
            index,
            mode,
            principal,
            id,
            Some(self.role.clone()),
        )
    }
    pub fn spawn_conflict(&mut self, index: usize) -> Result<Worker, Error> {
        // This setting belongs to this child only; no process-global env mutation.
        self.next += 1;
        let application = format!("{}_{}", self.schema, self.next);
        let mut child = Command::new(env!("CARGO_BIN_EXE_account-worker"))
            .args([&self.case, &index.to_string(), "apply", "1"])
            .env("EDGEAGENT_POSTGRES_URL", &self.url)
            .env("P08_SCHEMA", &self.schema)
            .env("P08_ROLE", &self.role)
            .env("P08_APPLICATION", &application)
            .env("P08_MESSAGE_ID", "conflicting-receipt")
            .env("P08_CONFLICT", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()?;
        let input = child.stdin.take();
        let output = BufReader::new(child.stdout.take().ok_or("worker stdout unavailable")?);
        Ok(Worker {
            application,
            child,
            input,
            output,
        })
    }
    pub async fn wait_for_root_lock(&mut self, application: &str) -> Result<(), Error> {
        tokio::time::timeout(Duration::from_secs(10),async {
            loop {
                let blocked:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_stat_activity WHERE application_name=$1 AND wait_event_type='Lock')").bind(application).fetch_one(&mut self.connection).await?;
                if blocked {return Ok::<_,Error>(());}
                tokio::task::yield_now().await;
            }
        }).await??;
        Ok(())
    }
    pub async fn assert_counts(
        &mut self,
        orders: i64,
        reservations: i64,
        outbox: i64,
        inbox: i64,
    ) -> Result<(), Error> {
        let actual=sqlx::query("SELECT (SELECT COUNT(*) FROM simulation_order) AS orders,(SELECT COUNT(*) FROM simulation_reservation) AS reservations,(SELECT COUNT(*) FROM edgeagent_message_outbox) AS outbox,(SELECT COUNT(*) FROM edgeagent_message_inbox) AS inbox").fetch_one(&mut self.connection).await?;
        assert_eq!(
            (
                actual.try_get::<i64, _>("orders")?,
                actual.try_get::<i64, _>("reservations")?,
                actual.try_get::<i64, _>("outbox")?,
                actual.try_get::<i64, _>("inbox")?
            ),
            (orders, reservations, outbox, inbox)
        );
        Ok(())
    }
    pub async fn assert_reserved(&mut self, cash: i64, quantity: i64) -> Result<(), Error> {
        let row=sqlx::query("SELECT COALESCE(SUM(cash_cents),0)::BIGINT AS cash,COALESCE(SUM(quantity),0)::BIGINT AS quantity FROM simulation_reservation").fetch_one(&mut self.connection).await?;
        assert_eq!(
            (
                row.try_get::<i64, _>("cash")?,
                row.try_get::<i64, _>("quantity")?
            ),
            (cash, quantity)
        );
        Ok(())
    }
    pub async fn outcome_bytes(&mut self, index: usize) -> Result<Vec<u8>, Error> {
        let scenario = Scenario::new(&self.case)?;
        let request = scenario.request(index)?;
        Ok(
            sqlx::query_scalar("SELECT outcome FROM simulation_order WHERE order_id=$1")
                .bind(request.identity().1)
                .fetch_one(&mut self.connection)
                .await?,
        )
    }
    pub async fn outcome(&mut self, index: usize) -> Result<OrderAdmission, Error> {
        Ok(MessageEnvelope::from_json(&self.outcome_bytes(index).await?)?.payload()?)
    }
    pub async fn checkpoints(&mut self) -> Result<(i64, i64, Vec<u8>, Vec<u8>), Error> {
        Ok(sqlx::query_as(
            "SELECT revision,input_revision,risk_checkpoint,run_checkpoint FROM simulation_account",
        )
        .fetch_one(&mut self.connection)
        .await?)
    }
    pub async fn audit_page(
        &mut self,
        after: Option<u64>,
        limit: usize,
        principal: u128,
    ) -> Result<edgeagent_simulation_postgres::AuditPage, Error> {
        let scenario = Scenario::new(&self.case)?;
        let context = scenario.context(principal)?;
        Ok(edgeagent_simulation_postgres::export_audit(
            &mut self.connection,
            &context,
            after,
            limit,
        )
        .await?)
    }
    pub async fn pinned_audit_page(
        &mut self,
        after: u64,
        owner_revision: u64,
    ) -> Result<edgeagent_simulation_postgres::AuditPage, Error> {
        let scenario = Scenario::new(&self.case)?;
        let context = scenario.context(1)?;
        Ok(context
            .history()
            .audit(&mut self.connection, Some(after), 8, Some(owner_revision))
            .await?)
    }
    pub async fn audit_frames(&mut self) -> Result<Vec<AccountAuditFrame>, Error> {
        collect_audit(&mut self.connection, &self.case).await
    }
    fn projector_schema(&self, rebuild: bool) -> String {
        format!("projector_{}_{}", self.schema, u8::from(rebuild))
    }

    pub async fn prepare_account_projector(
        &mut self,
        rebuild: bool,
    ) -> Result<sqlx::PgPool, Error> {
        self.prepare_projector_schema(rebuild, &edgeagent_audit_projector::store::MIGRATIONS)
            .await
    }

    async fn prepare_projector_schema(
        &mut self,
        rebuild: bool,
        migrations: &[&'static str],
    ) -> Result<sqlx::PgPool, Error> {
        let schema = self.projector_schema(rebuild);
        let role = format!("{schema}_reader");
        ddl(&mut self.connection, format!("CREATE SCHEMA {schema}")).await?;
        self.projector_schemas.push(schema.clone());
        let options: PgConnectOptions = self.url.parse()?;
        let mut owner =
            PgConnection::connect_with(&options.options([("search_path", schema.as_str())]))
                .await?;
        for migration in migrations {
            sqlx::raw_sql(*migration).execute(&mut owner).await?;
        }
        ddl(
            &mut owner,
            format!("CREATE ROLE {role} LOGIN PASSWORD 'p08-public-fixture-only'"),
        )
        .await?;
        ddl(
            &mut owner,
            format!("GRANT USAGE ON SCHEMA {schema} TO {role}"),
        )
        .await?;
        ddl(
            &mut owner,
            format!("GRANT SELECT, INSERT, UPDATE ON edgeagent_account_views TO {role}"),
        )
        .await?;
        self.account_projector_pool(rebuild).await
    }

    pub async fn account_projector_pool(&self, rebuild: bool) -> Result<sqlx::PgPool, Error> {
        let schema = self.projector_schema(rebuild);
        let options: PgConnectOptions = self.url.parse()?;
        Ok(sqlx::postgres::PgPoolOptions::new()
            .max_connections(2)
            .connect_with(
                options
                    .username(&format!("{schema}_reader"))
                    .password("p08-public-fixture-only")
                    .options([("search_path", schema.as_str())]),
            )
            .await?)
    }

    pub async fn prepare_evaluation_store(&mut self) -> Result<sqlx::PgPool, Error> {
        let pool = self.prepare_projector_before_reports().await?;
        self.apply_report_migration().await?;
        let schema = self.projector_schema(false);
        ddl(&mut self.connection, format!("GRANT SELECT,INSERT ON {schema}.edgeagent_evaluation_plans,{schema}.edgeagent_evaluation_reports TO {schema}_reader")).await?;
        Ok(pool)
    }

    pub async fn evaluation_trace(
        &mut self,
    ) -> Result<edgeagent_audit_projector::evaluation::OwnerTrace, Error> {
        upgrade::collect_evaluation_trace(&mut self.connection, &self.case).await
    }

    pub async fn projector_owner_page(
        &mut self,
        after: Option<u64>,
        limit: usize,
    ) -> Result<
        edgeagent_audit_projector::account::OwnerPage,
        edgeagent_audit_projector::error::Error,
    > {
        let page = self.audit_page(after, limit, 1).await.map_err(|_| {
            edgeagent_audit_projector::error::Error::new(
                edgeagent_audit_projector::error::Kind::Storage,
            )
        })?;
        Ok(edgeagent_audit_projector::account::OwnerPage {
            frames: page.frames,
            owner_revision: page.owner_revision,
        })
    }
    pub async fn evaluation_page(
        &mut self,
        after: Option<u64>,
        limit: usize,
        principal: u128,
    ) -> Result<edgeagent_simulation_postgres::EvaluationPage, Error> {
        let scenario = Scenario::new(&self.case)?;
        let context = scenario.context(principal)?;
        Ok(edgeagent_simulation_postgres::export_evaluation_trace(
            &mut self.connection,
            &context,
            after,
            limit,
        )
        .await?)
    }
    pub fn evaluation_checkpoint_time(&self, checkpoint: &[u8]) -> Result<i64, Error> {
        Ok(Scenario::new(&self.case)?
            .restore_run(checkpoint)?
            .now()
            .unix_parts()
            .0)
    }
    pub async fn evaluation_refusal(
        &mut self,
        after: Option<u64>,
        limit: usize,
        principal: u128,
        expected: &str,
    ) -> Result<(), Error> {
        let Err(error) = self.evaluation_page(after, limit, principal).await else {
            return Err("evaluation export returned a page instead of refusing".into());
        };
        let failure = error.downcast::<edgeagent_messaging::HandlerFailure>()?;
        assert_eq!(failure.code().as_str(), expected);
        Ok(())
    }

    pub async fn remove_audit_revision(&mut self, revision: i64) -> Result<(), Error> {
        sqlx::query("DELETE FROM simulation_account_audit WHERE revision=$1")
            .bind(revision)
            .execute(&mut self.connection)
            .await?;
        Ok(())
    }

    pub async fn substitute_evaluation_checkpoint(
        &mut self,
        revision: i64,
        earlier: i64,
    ) -> Result<(), Error> {
        sqlx::query("UPDATE simulation_account_audit target SET evaluation_checkpoint=source.evaluation_checkpoint FROM simulation_account_audit source WHERE target.revision=$1 AND source.revision=$2")
            .bind(revision)
            .bind(earlier)
            .execute(&mut self.connection)
            .await?;
        Ok(())
    }
    async fn audit_backup(&self) -> Result<Vec<u8>, Error> {
        backup_schemas(&[&self.schema]).await
    }

    pub async fn restore_audit_backup(&mut self) -> Result<Vec<AccountAuditFrame>, Error> {
        let archive = self.audit_backup().await?;
        let target = format!("{}_restore", self.schema);
        ddl(
            &mut self.connection,
            format!("CREATE DATABASE {target} TEMPLATE template0"),
        )
        .await?;
        let result = async {
            restore_archive(postgres_tool("pg_restore"), &target, &archive).await?;
            let options: PgConnectOptions = self.url.parse()?;
            let mut restored = PgConnection::connect_with(&options.database(&target)).await?;
            ddl(&mut restored, format!("SET search_path TO {}", self.schema)).await?;
            collect_audit(&mut restored, &self.case).await
        }
        .await;
        let cleanup = ddl(&mut self.connection, format!("DROP DATABASE {target}")).await;
        let frames = result?;
        cleanup?;
        Ok(frames)
    }

    pub async fn restore_audit_on_fresh_instance(&self) -> Result<Vec<AccountAuditFrame>, Error> {
        let archive = self.audit_backup().await?;
        self.with_restored_instance(&archive, async |options| {
            self.audit_on_restored_instance(options).await
        })
        .await
    }

    async fn with_restored_instance<T>(
        &self,
        archive: &[u8],
        inspect: impl AsyncFnOnce(PgConnectOptions) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let image =
            docker_output(postgres_compose().args(["images", "--quiet", "postgres"])).await?;
        let image = docker_id(&image)?;
        let name = format!("edgeagent-{}-audit-restore", self.schema);
        let created = docker_output(Command::new("docker").args([
            "create",
            "--name",
            &name,
            "--pull=never",
            "--publish",
            "127.0.0.1::5432",
            "--security-opt",
            "no-new-privileges:true",
            "--env",
            "POSTGRES_USER=edgeagent",
            "--env",
            "POSTGRES_PASSWORD=edgeagent-local-postgres",
            "--env",
            "POSTGRES_DB=edgeagent",
            image,
        ]))
        .await?;
        let id = docker_id(&created)?;
        let result = std::panic::AssertUnwindSafe(async {
            inspect(self.restore_into_instance(id, archive).await?).await
        })
        .catch_unwind()
        .await;
        let cleanup =
            docker_output(Command::new("docker").args(["rm", "--force", "--volumes", id])).await;
        match result {
            Ok(result) => result.and_then(|value| cleanup.map(|_| value)),
            Err(panic) => {
                cleanup?;
                std::panic::resume_unwind(panic)
            }
        }
    }

    async fn restore_into_instance(
        &self,
        id: &str,
        archive: &[u8],
    ) -> Result<PgConnectOptions, Error> {
        docker_output(Command::new("docker").args(["start", id])).await?;
        let mapping = docker_output(Command::new("docker").args(["port", id, "5432/tcp"])).await?;
        let port = mapping
            .trim()
            .strip_prefix("127.0.0.1:")
            .ok_or("restore port is not loopback")?
            .parse::<u16>()?;
        let options: PgConnectOptions = self.url.parse()?;
        let options = options.port(port);
        tokio::time::timeout(Duration::from_secs(45), async {
            loop {
                if PgConnection::connect_with(&options).await.is_ok() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        })
        .await
        .map_err(|_| "fresh PostgreSQL instance did not become ready")?;

        let mut restore = Command::new("docker");
        restore.args([
            "exec",
            "--interactive",
            id,
            "pg_restore",
            "--username=edgeagent",
            "--no-password",
        ]);
        restore_archive(restore, "edgeagent", archive).await?;
        Ok(options)
    }

    async fn audit_on_restored_instance(
        &self,
        options: PgConnectOptions,
    ) -> Result<Vec<AccountAuditFrame>, Error> {
        let mut owner = PgConnection::connect_with(&options).await?;
        ddl(&mut owner, format!("SET search_path TO {}", self.schema)).await?;
        ddl(
            &mut owner,
            format!(
                "CREATE ROLE {} LOGIN PASSWORD 'p08-public-fixture-only'",
                self.role
            ),
        )
        .await?;
        ddl(
            &mut owner,
            format!("GRANT USAGE ON SCHEMA {} TO {}", self.schema, self.role),
        )
        .await?;
        ddl(
            &mut owner,
            format!(
                "GRANT SELECT ON simulation_account, simulation_account_grant TO {}",
                self.role
            ),
        )
        .await?;
        ddl(
            &mut owner,
            format!(
                "GRANT SELECT, INSERT ON simulation_account_audit TO {}",
                self.role
            ),
        )
        .await?;

        let mut worker = PgConnection::connect_with(
            &options
                .username(&self.role)
                .password("p08-public-fixture-only"),
        )
        .await?;
        ddl(&mut worker, format!("SET search_path TO {}", self.schema)).await?;
        check_restored_audit_permissions(&mut worker, &self.case).await?;
        collect_audit(&mut worker, &self.case).await
    }
    pub async fn assert_audit_grants(&mut self) -> Result<(), Error> {
        let (update,delete):(bool,bool)=sqlx::query_as("SELECT has_table_privilege($1,'simulation_account_audit','UPDATE'),has_table_privilege($1,'simulation_account_audit','DELETE')").bind(&self.role).fetch_one(&mut self.connection).await?;
        assert!(!update && !delete);
        Ok(())
    }
    // Administrative fault injection only; runtime cannot delete this evidence.
    pub async fn remove_audit_history(&mut self) -> Result<(), Error> {
        sqlx::query("DELETE FROM simulation_account_audit")
            .execute(&mut self.connection)
            .await?;
        Ok(())
    }
    pub async fn restore_audit_history(
        &mut self,
        frames: &[edgeagent_contracts::audit::AccountAuditFrame],
    ) -> Result<(), Error> {
        for frame in frames {
            sqlx::query(
                "INSERT INTO simulation_account_audit(account,revision,payload) VALUES($1,$2,$3)",
            )
            .bind(&frame.state().account)
            .bind(i64::try_from(frame.state().revision)?)
            .bind(frame.encode()?)
            .execute(&mut self.connection)
            .await?;
        }
        Ok(())
    }
    pub async fn refresh_valuations(&mut self) -> Result<(), Error> {
        let mut transaction = self.connection.begin().await?;
        sqlx::query("SELECT account FROM simulation_account FOR UPDATE")
            .fetch_one(&mut *transaction)
            .await?;
        sqlx::query("UPDATE simulation_valuation SET valued_seconds=12")
            .execute(&mut *transaction)
            .await?;
        transaction.commit().await?;
        Ok(())
    }
    pub async fn execution_state(&mut self) -> Result<(i64, i64, i64, i64, i64, i64), Error> {
        Ok(sqlx::query_as("SELECT (SELECT cash_cents FROM simulation_account),(SELECT COALESCE(SUM(quantity),0)::BIGINT FROM simulation_inventory),(SELECT COALESCE(SUM(cost_cents),0)::BIGINT FROM simulation_position_cost),(SELECT COALESCE(SUM(consumed),0)::BIGINT FROM simulation_liquidity),(SELECT COUNT(*) FROM simulation_execution_receipt),(SELECT COALESCE(SUM(fee_delta),0)::BIGINT FROM simulation_execution_receipt)").fetch_one(&mut self.connection).await?)
    }
    pub async fn execution_outcome(&mut self, sequence: i64) -> Result<Vec<u8>, Error> {
        Ok(
            sqlx::query_scalar(
                "SELECT outcome FROM simulation_execution_receipt WHERE sequence=$1",
            )
            .bind(sequence)
            .fetch_one(&mut self.connection)
            .await?,
        )
    }
    pub async fn settlement_state(&mut self) -> Result<(i64, i64, i64, i64, i64, i64), Error> {
        Ok(sqlx::query_as("SELECT (SELECT cash_cents FROM simulation_account),(SELECT COALESCE(SUM(quantity),0)::BIGINT FROM simulation_inventory),(SELECT COALESCE(SUM(cost_cents),0)::BIGINT FROM simulation_position_cost),(SELECT COALESCE(SUM(cash_cents),0)::BIGINT FROM simulation_reservation),(SELECT COUNT(*) FROM simulation_settled_instrument),(SELECT COUNT(*) FROM simulation_settlement_receipt)").fetch_one(&mut self.connection).await?)
    }
    pub async fn settlement_outcome(
        &mut self,
        sequence: i64,
    ) -> Result<edgeagent_contracts::settlement::AccountSettlement, Error> {
        let bytes: Vec<u8> = sqlx::query_scalar(
            "SELECT outcome FROM simulation_settlement_receipt WHERE sequence=$1",
        )
        .bind(sequence)
        .fetch_one(&mut self.connection)
        .await?;
        let envelope = MessageEnvelope::from_json(&bytes)?;
        edgeagent_contracts::settlement::DEFINITIONS[1].validate_envelope(&envelope)?;
        Ok(envelope.payload()?)
    }
    pub async fn tamper_settlement(&mut self) -> Result<(), Error> {
        sqlx::query("UPDATE simulation_settlement_config SET canonical=set_byte(canonical,0,0)")
            .execute(&mut self.connection)
            .await?;
        Ok(())
    }
    pub async fn assert_settlement_journals(&mut self) -> Result<(), Error> {
        let scenario = Scenario::new(&self.case)?;
        for index in 0..2 {
            let request = scenario.request(index)?;
            let bytes:Vec<u8>=sqlx::query_scalar("SELECT COALESCE(x.journal,o.admission_journal) FROM simulation_order o LEFT JOIN simulation_execution_order x USING(account,order_id) WHERE o.order_id=$1").bind(request.identity().1).fetch_one(&mut self.connection).await?;
            let order = scenario.restore_order(index, &bytes)?;
            assert!(matches!(
                order.state().0,
                edgeagent_simulation_domain::orders::OrderStatus::Expired
                    | edgeagent_simulation_domain::orders::OrderStatus::Rejected
            ));
        }
        Ok(())
    }
    pub async fn tamper_execution_artifact(&mut self, profile: bool) -> Result<(), Error> {
        if profile {
            sqlx::query("UPDATE simulation_execution_config SET profile=set_byte(profile,0,0)")
                .execute(&mut self.connection)
                .await?;
        } else {
            sqlx::query("UPDATE simulation_execution_config SET canonical=set_byte(canonical,0,0)")
                .execute(&mut self.connection)
                .await?;
        }
        Ok(())
    }
    pub async fn assert_ledger_and_valuation(&mut self, realized: i64) -> Result<(), Error> {
        let facts: Vec<Vec<u8>> = sqlx::query_scalar(
            "SELECT outcome FROM simulation_execution_receipt ORDER BY sequence",
        )
        .fetch_all(&mut self.connection)
        .await?;
        for fact in facts {
            let envelope = MessageEnvelope::from_json(&fact)?;
            edgeagent_contracts::execution::DEFINITIONS[1].validate_envelope(&envelope)?;
            let decision: edgeagent_contracts::execution::ExecutionDecision = envelope.payload()?;
            assert_eq!(decision.postings().iter().sum::<i128>(), 0);
            assert!(matches!(
                decision.allocation().3,
                "buy_to_open" | "sell_to_close"
            ));
        }
        let row=sqlx::query("SELECT COALESCE(SUM(cash_delta+position_delta+realized_delta+fee_delta),0)::BIGINT AS balance,COALESCE(SUM(realized_delta),0)::BIGINT AS realized FROM simulation_execution_receipt").fetch_one(&mut self.connection).await?;
        assert_eq!(row.try_get::<i64, _>("balance")?, 0);
        assert_eq!(row.try_get::<i64, _>("realized")?, realized);
        let refreshed:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM simulation_valuation WHERE valued_seconds<>0 OR valued_nanos<>0)").fetch_one(&mut self.connection).await?;
        assert!(!refreshed, "execution cannot invent a fresh risk mark");
        Ok(())
    }
    pub async fn tamper_quote(&mut self) -> Result<(), Error> {
        let mut transaction = self.connection.begin().await?;
        sqlx::query("SELECT account FROM simulation_account FOR UPDATE")
            .fetch_one(&mut *transaction)
            .await?;
        sqlx::query(
            "UPDATE simulation_quote SET canonical=set_byte(canonical,0,0) WHERE input_revision=1",
        )
        .execute(&mut *transaction)
        .await?;
        transaction.commit().await?;
        Ok(())
    }
    async fn cleanup(&mut self) -> Result<(), Error> {
        self.connection.execute("SET search_path TO public").await?;
        for schema in &self.projector_schemas {
            ddl(
                &mut self.connection,
                format!("DROP SCHEMA {schema} CASCADE"),
            )
            .await?;
            ddl(
                &mut self.connection,
                format!("DROP ROLE IF EXISTS {schema}_reader"),
            )
            .await?;
        }
        ddl(
            &mut self.connection,
            format!("DROP SCHEMA IF EXISTS {} CASCADE", self.schema),
        )
        .await?;
        if let Some(role) = &self.successor_role {
            ddl(&mut self.connection, format!("DROP ROLE IF EXISTS {role}")).await?;
        }
        ddl(
            &mut self.connection,
            format!("DROP ROLE IF EXISTS {}", self.role),
        )
        .await?;
        Ok(())
    }
    pub async fn finish(
        mut self,
        result: std::thread::Result<Result<(), Error>>,
    ) -> Result<(), Error> {
        let cleanup = self.cleanup().await;
        match result {
            Ok(result) => result.and(cleanup),
            Err(panic) => {
                cleanup?;
                std::panic::resume_unwind(panic)
            }
        }
    }
}
async fn collect_audit(
    connection: &mut PgConnection,
    case: &str,
) -> Result<Vec<AccountAuditFrame>, Error> {
    let scenario = Scenario::new(case)?;
    let context = scenario.context(1)?;
    let mut frames = Vec::new();
    let mut cursor = None;
    loop {
        let page =
            edgeagent_simulation_postgres::export_audit(connection, &context, cursor, 2).await?;
        if page.frames.is_empty() {
            return Ok(frames);
        }
        cursor = page.frames.last().map(|frame| frame.state().revision);
        frames.extend(page.frames);
    }
}

async fn check_restored_audit_permissions(
    connection: &mut PgConnection,
    case: &str,
) -> Result<(), Error> {
    let scenario = Scenario::new(case)?;
    let unauthorized =
        edgeagent_simulation_postgres::export_audit(connection, &scenario.context(2)?, None, 2)
            .await;
    if !unauthorized.is_err_and(|error| error.code().as_str() == "audit_unauthorized") {
        return Err("restored audit export must refuse the ungranted principal".into());
    }
    // Exercise the real SQL permissions without fabricating a retained revision.
    connection.execute("INSERT INTO simulation_account_audit(account,revision,payload) SELECT account,revision,payload FROM simulation_account_audit WHERE false").await?;
    for sql in [
        "UPDATE simulation_account_audit SET payload=payload WHERE false",
        "DELETE FROM simulation_account_audit WHERE false",
    ] {
        if !connection.execute(sql).await.is_err_and(|error| {
            error
                .as_database_error()
                .and_then(|database| database.code())
                .as_deref()
                == Some("42501")
        }) {
            return Err(format!("restored audit writer must be denied: {sql}").into());
        }
    }
    Ok(())
}

async fn restore_archive(
    mut command: Command,
    database: &str,
    archive: &[u8],
) -> Result<(), Error> {
    let mut restore = command
        .args([
            "--dbname",
            database,
            "--single-transaction",
            "--no-owner",
            "--no-acl",
        ])
        .stdin(Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    tokio::time::timeout(Duration::from_secs(30), async {
        let mut input = restore.stdin.take().ok_or("pg_restore stdin unavailable")?;
        let transfer = input.write_all(archive).await;
        drop(input);
        let status = restore.wait().await?;
        if !status.success() {
            return Err(format!("account fixture pg_restore failed: {status}").into());
        }
        Ok(transfer?)
    })
    .await?
}

async fn backup_schemas(schemas: &[&str]) -> Result<Vec<u8>, Error> {
    let mut command = postgres_tool("pg_dump");
    command.args(["--dbname=edgeagent", "--format=custom", "--strict-names"]);
    for schema in schemas {
        command.args(["--schema", schema]);
    }
    let dump = tokio::time::timeout(
        Duration::from_secs(30),
        command
            .stdin(Stdio::null())
            .stderr(Stdio::inherit())
            .output(),
    )
    .await??;
    if !dump.status.success() {
        return Err(format!("account fixture pg_dump failed: {}", dump.status).into());
    }
    Ok(dump.stdout)
}

async fn docker_output(command: &mut Command) -> Result<String, Error> {
    let output = tokio::time::timeout(
        Duration::from_secs(30),
        command
            .stdin(Stdio::null())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .output(),
    )
    .await??;
    if !output.status.success() {
        return Err(format!("account restore Docker command failed: {}", output.status).into());
    }
    Ok(String::from_utf8(output.stdout)?)
}

fn docker_id(output: &str) -> Result<&str, Error> {
    let id = output.trim();
    if id.len() == 64 && id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        Ok(id)
    } else {
        Err("invalid Docker resource identity for account restore".into())
    }
}

fn postgres_compose() -> Command {
    let mut command = Command::new("docker");
    command
        .current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
        .args([
            "compose",
            "--env-file",
            "deploy/local/.env.example",
            "-f",
            "deploy/local/compose.yaml",
        ])
        .kill_on_drop(true);
    command
}

fn postgres_tool(tool: &str) -> Command {
    let mut command = postgres_compose();
    command.args([
        "exec",
        "-T",
        "postgres",
        tool,
        "--username=edgeagent",
        "--no-password",
    ]);
    command
}

async fn ddl(connection: &mut PgConnection, sql: String) -> Result<(), Error> {
    // Only numeric PID/counter-owned identifiers enter this fixture-only DDL.
    // No user strings, evidence or financial values enter SQL identifiers.
    sqlx::raw_sql(sqlx::AssertSqlSafe(sql))
        .execute(connection)
        .await?;
    Ok(())
}
impl Worker {
    pub async fn stage(&mut self, expected: &str) -> Result<(), Error> {
        let mut line = String::new();
        tokio::time::timeout(Duration::from_secs(15), self.output.read_line(&mut line)).await??;
        if line.trim() != expected {
            return Err("worker did not reach requested barrier".into());
        }
        Ok(())
    }
    pub async fn release(&mut self) -> Result<(), Error> {
        let input = self.input.as_mut().ok_or("worker stdin unavailable")?;
        input.write_all(b"x").await?;
        input.flush().await?;
        Ok(())
    }
    pub async fn success(&mut self) -> Result<(), Error> {
        let status = tokio::time::timeout(Duration::from_secs(30), self.child.wait()).await??;
        if !status.success() {
            let mut stage = String::new();
            self.output.read_line(&mut stage).await?;
            return Err(format!("account worker unexpectedly failed: {}", stage.trim()).into());
        }
        Ok(())
    }
    pub async fn failure(&mut self, code: &str) -> Result<(), Error> {
        self.stage(&format!("REJECT {code}")).await?;
        let status = tokio::time::timeout(Duration::from_secs(30), self.child.wait()).await??;
        if status.success() {
            return Err("account worker unexpectedly succeeded".into());
        }
        Ok(())
    }
    pub async fn kill(&mut self) -> Result<(), Error> {
        self.child.kill().await?;
        self.child.wait().await?;
        Ok(())
    }
}
