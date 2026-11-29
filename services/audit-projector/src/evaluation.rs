//! Private retention of frozen plans and reports derived from owner traces.
use crate::error::{Error, Kind};
use edgeagent_audit_domain::evaluation::{EvaluationPlan, EvaluationSample, EvaluationTrace};
use edgeagent_contracts::audit::AccountAuditFrame;
use sqlx::PgPool;

/// One complete authenticated owner trace, in revision order.
pub struct OwnerTrace {
    /// Exact audit frames and their same-commit run checkpoints.
    pub records: Vec<(AccountAuditFrame, Vec<u8>)>,
    /// Owner-observed revision of this trace.
    pub owner_revision: u64,
}

/// Retained canonical evaluation report and its byte identity.
pub struct RetainedReport {
    /// Canonical evaluation JSON, including the ordered owner trace identities.
    pub bytes: Vec<u8>,
    /// SHA-256 of the canonical bytes.
    pub digest: [u8; 32],
}

/// Internal evaluation retention bound to one verified caller scope.
pub struct EvaluationStore {
    pool: PgPool,
    scope: String,
}

impl EvaluationStore {
    /// Bind a prepared private database pool and trusted scope.
    pub fn new(pool: PgPool, scope: String) -> Result<Self, Error> {
        if !crate::store::token(&scope) {
            return Err(Error::new(Kind::Scope));
        }
        Ok(Self { pool, scope })
    }

    /// Check for the exact frozen plan within this scope.
    pub async fn registered(&self, plan: &EvaluationPlan<'_>) -> Result<bool, Error> {
        let bytes = sqlx::query_scalar!(
            "SELECT plan FROM edgeagent_evaluation_plans WHERE caller_scope=$1 AND plan_digest=$2",
            self.scope,
            &plan.digest().bytes()[..],
        )
        .fetch_optional(&self.pool)
        .await?;
        match bytes {
            None => Ok(false),
            Some(bytes) if bytes == plan.canonical_bytes() => Ok(true),
            Some(_) => Err(Error::new(Kind::Conflict)),
        }
    }

    /// Commit registration before invoking trusted, finite owner composition.
    /// A repeated invocation recovers a retained report. An existing incomplete
    /// registration requires owner reconciliation through `retain`, not redispatch.
    pub async fn run(
        &self,
        plan: &EvaluationPlan<'_>,
        execute: impl AsyncFnOnce() -> Result<Vec<OwnerTrace>, Error>,
    ) -> Result<RetainedReport, Error> {
        let inserted = sqlx::query!(
            "INSERT INTO edgeagent_evaluation_plans(caller_scope,plan_digest,plan)
             VALUES($1,$2,$3) ON CONFLICT(caller_scope,plan_digest) DO NOTHING",
            self.scope,
            &plan.digest().bytes()[..],
            plan.canonical_bytes(),
        )
        .execute(&self.pool)
        .await?;
        if inserted.rows_affected() == 0 {
            return self
                .report(plan)
                .await?
                .ok_or_else(|| Error::new(Kind::Gap));
        }
        let traces = execute().await?;
        self.retain(plan, &traces).await
    }

    /// Validate and retain a report from exact owner exports for an existing
    /// registration. Composition authenticates every trace under the same scope.
    pub async fn retain(
        &self,
        plan: &EvaluationPlan<'_>,
        traces: &[OwnerTrace],
    ) -> Result<RetainedReport, Error> {
        if !self.registered(plan).await? {
            return Err(Error::new(Kind::Gap));
        }
        let samples = traces
            .iter()
            .map(|trace| {
                trace
                    .records
                    .iter()
                    .map(|(frame, checkpoint)| EvaluationSample { frame, checkpoint })
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>();
        let evaluated = traces
            .iter()
            .zip(&samples)
            .map(|(trace, samples)| EvaluationTrace {
                samples,
                owner_revision: trace.owner_revision,
            })
            .collect::<Vec<_>>();
        let bytes = plan
            .evaluate(&evaluated)
            .and_then(|report| report.encode())
            .map_err(|error| Error::caused(Kind::Invalid, error))?;
        sqlx::query!(
            "INSERT INTO edgeagent_evaluation_reports(caller_scope,plan_digest,report,report_digest)
             VALUES($1,$2,$3,sha256($3)) ON CONFLICT(caller_scope,plan_digest) DO NOTHING",
            self.scope,
            &plan.digest().bytes()[..],
            &bytes,
        )
        .execute(&self.pool)
        .await?;
        let report = self
            .report(plan)
            .await?
            .ok_or_else(|| Error::new(Kind::Corrupt))?;
        if report.bytes != bytes {
            return Err(Error::new(Kind::Conflict));
        }
        Ok(report)
    }

    /// Read the canonical report for this exact scoped registration.
    pub async fn report(&self, plan: &EvaluationPlan<'_>) -> Result<Option<RetainedReport>, Error> {
        if !self.registered(plan).await? {
            return Ok(None);
        }
        let row = sqlx::query!(
            "SELECT report, report_digest FROM edgeagent_evaluation_reports WHERE caller_scope=$1 AND plan_digest=$2",
            self.scope,
            &plan.digest().bytes()[..],
        ).fetch_optional(&self.pool).await?;
        row.map(|row| {
            Ok(RetainedReport {
                bytes: row.report,
                digest: row
                    .report_digest
                    .try_into()
                    .map_err(|_| Error::new(Kind::Corrupt))?,
            })
        })
        .transpose()
    }
}
