//! Disposable account, order and risk views. Only the projector owns this store.
use crate::error::{Error, Kind};
use edgeagent_audit_domain::{AccountProjection, ReplayOutcome};
use edgeagent_contracts::audit::AccountAuditFrame;
use sqlx::PgPool;

/// Checked account history from a trusted, scoped owner reader.
pub struct OwnerPage {
    /// Consecutive records after the requested exclusive revision cursor.
    pub frames: Vec<AccountAuditFrame>,
    /// Owner revision observed before reading the immutable page.
    pub owner_revision: u64,
}

/// Internal reader and writer bound to one trusted caller scope.
pub struct AccountStore {
    pool: PgPool,
    scope: String,
    capacity: usize,
}

impl AccountStore {
    /// Bind a private projector pool and the receipt capacity for new views.
    pub fn new(pool: PgPool, scope: String, capacity: usize) -> Result<Self, Error> {
        if !crate::store::token(&scope) || !(1..=8193).contains(&capacity) {
            return Err(Error::new(Kind::Invalid));
        }
        Ok(Self {
            pool,
            scope,
            capacity,
        })
    }

    /// Read a stored view against its original authenticated genesis. The
    /// caller must bind the owner read to the store's configured scope.
    pub async fn read(
        &self,
        genesis: &AccountAuditFrame,
    ) -> Result<Option<AccountProjection>, Error> {
        let row = sqlx::query!(
            "SELECT revision, checkpoint FROM edgeagent_account_views WHERE caller_scope=$1 AND account=$2",
            self.scope,
            genesis.state().account,
        )
        .fetch_optional(&self.pool)
        .await?;
        row.map(|row| restore(genesis, row.revision, &row.checkpoint))
            .transpose()
    }

    /// Apply an authenticated owner delivery. Composition must verify the
    /// scope and origin of both frames before calling this internal adapter.
    /// A duplicate leaves progress unchanged. A gap returns without a write.
    pub async fn apply(
        &self,
        genesis: &AccountAuditFrame,
        frame: AccountAuditFrame,
    ) -> Result<AccountProjection, Error> {
        self.apply_page(genesis, [frame]).await
    }

    /// Catch up to the head observed during the initial scoped genesis read.
    /// The caller binds `fetch` to an authenticated owner export for this scope.
    /// Each page commits separately. On failure, retry from the persisted prefix.
    pub async fn catch_up(
        &self,
        mut fetch: impl AsyncFnMut(Option<u64>, usize) -> Result<OwnerPage, Error>,
    ) -> Result<AccountProjection, Error> {
        let first = fetch(None, 1).await?;
        let target = first.owner_revision;
        let [genesis] = first.frames.try_into().map_err(|_| Error::new(Kind::Gap))?;
        if target > 8192 || genesis.state().revision != 0 {
            return Err(Error::new(Kind::Invalid));
        }
        let mut view = match self.read(&genesis).await? {
            Some(view) => view,
            None => self.apply_page(&genesis, []).await?,
        };
        view.lag(target)?;
        while view.state().revision < target {
            let after = view.state().revision;
            let limit = (target - after).min(8) as usize;
            let page = fetch(Some(after), limit).await?;
            if page.owner_revision < target
                || page.frames.len() != limit
                || page
                    .frames
                    .iter()
                    .zip(after + 1..)
                    .any(|(frame, expected)| frame.state().revision != expected)
            {
                return Err(Error::new(Kind::Gap));
            }
            view = self.apply_page(&genesis, page.frames).await?;
        }
        Ok(view)
    }

    async fn apply_page(
        &self,
        genesis: &AccountAuditFrame,
        frames: impl IntoIterator<Item = AccountAuditFrame>,
    ) -> Result<AccountProjection, Error> {
        let baseline = AccountProjection::new(genesis.clone(), self.capacity)?;
        let bytes = baseline.checkpoint()?;
        let account = &genesis.state().account;
        let mut tx = self.pool.begin().await?;
        sqlx::query!("SET TRANSACTION ISOLATION LEVEL READ COMMITTED")
            .execute(&mut *tx)
            .await?;
        sqlx::query!("SET LOCAL lock_timeout = '5s'")
            .execute(&mut *tx)
            .await?;
        sqlx::query!("SET LOCAL statement_timeout = '15s'")
            .execute(&mut *tx)
            .await?;
        sqlx::query!(
            "INSERT INTO edgeagent_account_views(caller_scope,account,revision,checkpoint)
             VALUES($1,$2,0,$3) ON CONFLICT(caller_scope,account) DO NOTHING",
            self.scope,
            account,
            bytes,
        )
        .execute(&mut *tx)
        .await?;
        let row = sqlx::query!(
            "SELECT revision, checkpoint FROM edgeagent_account_views WHERE caller_scope=$1 AND account=$2 FOR UPDATE",
            self.scope, account,
        ).fetch_one(&mut *tx).await?;
        let mut view = restore(genesis, row.revision, &row.checkpoint)?;
        let mut advanced = false;
        for frame in frames {
            advanced |= view.apply(frame)? == ReplayOutcome::Applied;
        }
        if advanced {
            let revision =
                i64::try_from(view.state().revision).map_err(|_| Error::new(Kind::Corrupt))?;
            let checkpoint = view.checkpoint()?;
            sqlx::query!(
                "UPDATE edgeagent_account_views SET revision=$3,checkpoint=$4 WHERE caller_scope=$1 AND account=$2",
                self.scope, account, revision, checkpoint,
            ).execute(&mut *tx).await?;
        }
        tx.commit().await?;
        Ok(view)
    }
}

fn restore(
    genesis: &AccountAuditFrame,
    revision: i64,
    checkpoint: &[u8],
) -> Result<AccountProjection, Error> {
    let view = AccountProjection::restore(genesis, checkpoint)?;
    if u64::try_from(revision).ok() != Some(view.state().revision) {
        return Err(Error::new(Kind::Corrupt));
    }
    Ok(view)
}
