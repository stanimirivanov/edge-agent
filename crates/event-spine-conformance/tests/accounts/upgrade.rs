//! Compatibility rehearsal using private synthetic schemas and pinned historical binaries.
use super::*;
use edgeagent_audit_projector::evaluation::OwnerTrace;
use edgeagent_audit_projector::store::MIGRATIONS;

const OWNER_TRACE_MIGRATION: &str =
    include_str!("../../../simulation-postgres/migrations/0005_evaluation_trace.sql");
const LEGACY_TRIAL_WRITE: &str = "INSERT INTO simulation_account_audit(account,revision,payload)
    SELECT account,revision+1,payload FROM simulation_account_audit WHERE revision=1";

impl Database {
    pub async fn with_restored_evaluation(
        &self,
        owners: &[Self],
        inspect: impl AsyncFnOnce(sqlx::PgPool, Vec<OwnerTrace>) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let projector = self.projector_schema(false);
        let mut schemas = vec![projector.as_str()];
        schemas.extend(owners.iter().map(|owner| owner.schema.as_str()));
        let archive = backup_schemas(&schemas).await?;
        self.with_restored_instance(&archive, async |options| {
            let mut admin = PgConnection::connect_with(&options).await?;
            let trace_role = format!("{}_trace_reader", self.schema);
            let view_role = format!("{}_view_reader", self.schema);
            for role in [&trace_role, &view_role] {
                ddl(&mut admin, format!("CREATE ROLE {role} LOGIN PASSWORD 'p08-public-fixture-only'")).await?;
            }
            let mut traces = Vec::new();
            for owner in owners {
                let schema = &owner.schema;
                ddl(&mut admin, format!("GRANT USAGE ON SCHEMA {schema} TO {trace_role}")).await?;
                ddl(&mut admin, format!("SET search_path TO {schema}")).await?;
                ddl(&mut admin, format!("GRANT SELECT ON simulation_account, simulation_account_grant, simulation_account_audit TO {trace_role}")).await?;
                let mut reader = PgConnection::connect_with(&options.clone().username(&trace_role).password("p08-public-fixture-only").options([("search_path", schema.as_str())])).await?;
                traces.push(collect_evaluation_trace(&mut reader, &owner.case).await?);
            }
            ddl(&mut admin, format!("GRANT USAGE ON SCHEMA {projector} TO {view_role}")).await?;
            ddl(&mut admin, format!("SET search_path TO {projector}")).await?;
            ddl(&mut admin, format!("GRANT SELECT, INSERT, UPDATE ON edgeagent_account_views TO {view_role}")).await?;
            ddl(&mut admin, format!("GRANT SELECT, INSERT ON edgeagent_evaluation_plans, edgeagent_evaluation_reports TO {view_role}")).await?;
            let pool = sqlx::postgres::PgPoolOptions::new().max_connections(2)
                .connect_with(options.username(&view_role).password("p08-public-fixture-only").options([("search_path", projector.as_str())])).await?;
            inspect(pool, traces).await
        }).await
    }

    pub async fn new_legacy() -> Result<Self, Error> {
        let owner_v1 = edgeagent_simulation_postgres::MIGRATION_SQL
            .strip_suffix(OWNER_TRACE_MIGRATION)
            .ok_or("owner trace migration is no longer the final fixture migration")?;
        Self::new_with_schema("cash", owner_v1).await
    }

    pub fn spawn_legacy(&mut self, index: usize, id: &str) -> Result<Worker, Error> {
        let binary = std::env::var_os("EDGEAGENT_LEGACY_ACCOUNT_WORKER").ok_or(
            "run the protected account-admission-processes gate to build the legacy writer",
        )?;
        self.command(&binary, index, "apply", 1, id, Some(self.role.clone()))
    }

    pub async fn spawn_successor(&mut self, index: usize, id: &str) -> Result<Worker, Error> {
        let role = format!("{}_successor", self.role);
        ddl(
            &mut self.connection,
            format!("CREATE ROLE {role} LOGIN PASSWORD 'p08-public-fixture-only'"),
        )
        .await?;
        self.successor_role = Some(role.clone());
        ddl(
            &mut self.connection,
            format!(
                "GRANT {} TO {role}; GRANT INSERT ON simulation_account_audit TO {role}",
                self.role
            ),
        )
        .await?;
        self.command(
            env!("CARGO_BIN_EXE_account-worker").as_ref(),
            index,
            "apply",
            1,
            id,
            Some(role),
        )
    }

    pub async fn prepare_projector_before_reports(&mut self) -> Result<sqlx::PgPool, Error> {
        self.prepare_projector_schema(false, &MIGRATIONS[..3]).await
    }

    pub async fn upgrade_and_fence_legacy_writer(&mut self) -> Result<(), Error> {
        let mut tx = self.connection.begin().await?;
        sqlx::raw_sql(OWNER_TRACE_MIGRATION)
            .execute(&mut *tx)
            .await?;
        sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
            "REVOKE INSERT ON simulation_account_audit FROM {}",
            self.role
        )))
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        self.apply_report_migration().await
    }

    pub(super) async fn apply_report_migration(&self) -> Result<(), Error> {
        let options: PgConnectOptions = self.url.parse()?;
        let schema = self.projector_schema(false);
        let mut projector =
            PgConnection::connect_with(&options.options([("search_path", schema.as_str())]))
                .await?;
        sqlx::raw_sql(MIGRATIONS[3]).execute(&mut projector).await?;
        Ok(())
    }

    async fn legacy_worker(&self) -> Result<PgConnection, Error> {
        let options: PgConnectOptions = self.url.parse()?;
        Ok(PgConnection::connect_with(
            &options
                .username(&self.role)
                .password("p08-public-fixture-only")
                .options([("search_path", self.schema.as_str())]),
        )
        .await?)
    }

    pub async fn legacy_audit_frames(&self) -> Result<Vec<AccountAuditFrame>, Error> {
        collect_audit(&mut self.legacy_worker().await?, &self.case).await
    }

    async fn legacy_trial_write(
        &self,
    ) -> Result<Result<sqlx::postgres::PgQueryResult, sqlx::Error>, Error> {
        let mut worker = self.legacy_worker().await?;
        let mut tx = worker.begin().await?;
        let result = sqlx::query(LEGACY_TRIAL_WRITE).execute(&mut *tx).await;
        tx.rollback().await?;
        Ok(result)
    }

    pub async fn prove_legacy_write_allowed(&self) -> Result<(), Error> {
        assert_eq!(self.legacy_trial_write().await??.rows_affected(), 1);
        Ok(())
    }

    pub async fn prove_legacy_write_denied(&self) -> Result<(), Error> {
        let Err(error) = self.legacy_trial_write().await? else {
            return Err("legacy audit write succeeded after the grant was fenced".into());
        };
        assert_eq!(
            error
                .as_database_error()
                .and_then(|error| error.code())
                .as_deref(),
            Some("42501")
        );
        Ok(())
    }
}

pub(super) async fn collect_evaluation_trace(
    connection: &mut PgConnection,
    case: &str,
) -> Result<OwnerTrace, Error> {
    let scenario = Scenario::new(case)?;
    let context = scenario.context(1)?;
    let mut after = None;
    let mut records = Vec::new();
    loop {
        let page =
            edgeagent_simulation_postgres::export_evaluation_trace(connection, &context, after, 8)
                .await?;
        if page.owner_revision != 9 {
            return Err("synthetic evaluation case has an incomplete owner history".into());
        }
        after = page
            .samples
            .last()
            .map(|sample| sample.frame.state().revision);
        records.extend(
            page.samples
                .into_iter()
                .map(|sample| (sample.frame, sample.checkpoint)),
        );
        if after == Some(page.owner_revision) {
            return Ok(OwnerTrace {
                records,
                owner_revision: page.owner_revision,
            });
        }
    }
}
