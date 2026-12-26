//! Repository for `usage_records`.
//!
//! One row is written per finished run (see `lanting_agent::RunExecutor`). The same
//! table backs two read paths:
//!
//! * `GET /usage` sums `input_tokens` / `output_tokens` and counts the runs of
//!   a space over a time window ([`sum_by_space`]);
//! * the daily quota counts the runs of a space since midnight
//!   ([`count_runs`]).

use chrono::{DateTime, Utc};
use lanting_types::{RunId, SessionId, SpaceId};
use uuid::Uuid;

use crate::error::{Result, StoreError};
use crate::models::UsageRecordRow;
use crate::tx::TenantTx;

/// Fields required to record the usage of one run.
#[derive(Clone, Debug)]
pub struct NewUsage<'a> {
    /// Session the run belonged to.
    pub session_id: SessionId,
    /// Run the usage is accounted for.
    pub run_id: RunId,
    /// Provider adapter that served the run.
    pub provider: &'a str,
    /// Model the run executed against.
    pub model: &'a str,
    /// Prompt tokens consumed.
    pub input_tokens: u32,
    /// Completion tokens produced.
    pub output_tokens: u32,
}

/// Totals of a usage query.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UsageSummary {
    /// Sum of `input_tokens`.
    pub input_tokens: i64,
    /// Sum of `output_tokens`.
    pub output_tokens: i64,
    /// Number of distinct runs recorded in the window.
    pub runs: i64,
}

/// Records the usage of one run.
///
/// `space_id` is copied from the session inside the statement, so the caller
/// cannot file usage under a space the session does not belong to. A session
/// that does not exist in this tenant yields [`StoreError::NotFound`].
pub async fn insert(tx: &mut TenantTx<'_>, new: NewUsage<'_>) -> Result<UsageRecordRow> {
    let id = Uuid::new_v4();
    let tenant_id = tx.tenant_id();

    let row = sqlx::query_as::<_, UsageRecordRow>(
        "INSERT INTO usage_records
             (id, tenant_id, space_id, session_id, run_id, provider, model, input_tokens, output_tokens)
         SELECT $1, $2, s.space_id, s.id, $3, $4, $5, $6, $7
           FROM sessions AS s
          WHERE s.tenant_id = $2 AND s.id = $8
         RETURNING *",
    )
    .bind(id)
    .bind(tenant_id.into_inner())
    .bind(new.run_id.into_inner())
    .bind(new.provider)
    .bind(new.model)
    .bind(i64::from(new.input_tokens))
    .bind(i64::from(new.output_tokens))
    .bind(new.session_id.into_inner())
    .fetch_optional(tx.conn())
    .await?;

    row.ok_or_else(|| StoreError::not_found("session", new.session_id))
}

/// Sums the tokens and counts the runs of `space_id` with
/// `from <= created_at < to`.
pub async fn sum_by_space(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    from: DateTime<Utc>,
    to: DateTime<Utc>,
) -> Result<UsageSummary> {
    let tenant_id = tx.tenant_id();

    let row: (i64, i64, i64) = sqlx::query_as(
        "SELECT COALESCE(SUM(input_tokens), 0)::bigint,
                COALESCE(SUM(output_tokens), 0)::bigint,
                COUNT(DISTINCT run_id)::bigint
           FROM usage_records
          WHERE tenant_id = $1
            AND space_id = $2
            AND created_at >= $3
            AND created_at < $4",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(from)
    .bind(to)
    .fetch_one(tx.conn())
    .await?;

    Ok(UsageSummary {
        input_tokens: row.0,
        output_tokens: row.1,
        runs: row.2,
    })
}

/// Counts the distinct runs of `space_id` with `from <= created_at < to`.
///
/// This is the query behind `LANTING_QUOTA_MAX_RUNS_PER_DAY`.
pub async fn count_runs(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    from: DateTime<Utc>,
    to: DateTime<Utc>,
) -> Result<i64> {
    let tenant_id = tx.tenant_id();

    let runs: i64 = sqlx::query_scalar(
        "SELECT COUNT(DISTINCT run_id)::bigint
           FROM usage_records
          WHERE tenant_id = $1
            AND space_id = $2
            AND created_at >= $3
            AND created_at < $4",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(from)
    .bind(to)
    .fetch_one(tx.conn())
    .await?;

    Ok(runs)
}
