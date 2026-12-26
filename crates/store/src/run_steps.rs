//! Repository for `run_steps`.
//!
//! `(run_id, step_index)` is the idempotency key of a step: replaying a run
//! re-uses the same row instead of creating a duplicate.

use lanting_types::{RunId, StepId};
use serde_json::Value;
use uuid::Uuid;

use crate::error::{Result, StoreError};
use crate::models::{StepRow, StepStatus};
use crate::tx::TenantTx;

/// Creates the step `(run_id, step_index)` if it does not exist yet and
/// returns the stored row.
///
/// Repeating the call with the same arguments converges on the same row: the
/// unique index on `(run_id, step_index)` turns the insert into an update of
/// the existing step, so the step id stays stable.
pub async fn upsert_step(
    tx: &mut TenantTx<'_>,
    run_id: RunId,
    step_index: i32,
    kind: &str,
    input: Option<Value>,
) -> Result<StepRow> {
    let id = StepId::new(Uuid::new_v4());
    let tenant_id = tx.tenant_id();

    let row = sqlx::query_as::<_, StepRow>(
        "INSERT INTO run_steps (id, tenant_id, run_id, step_index, kind, input, status)
         VALUES ($1, $2, $3, $4, $5, $6, 'pending')
         ON CONFLICT (run_id, step_index) DO UPDATE
            SET kind = EXCLUDED.kind,
                input = COALESCE(EXCLUDED.input, run_steps.input)
         RETURNING *",
    )
    .bind(id.into_inner())
    .bind(tenant_id.into_inner())
    .bind(run_id.into_inner())
    .bind(step_index)
    .bind(kind)
    .bind(input)
    .fetch_one(tx.conn())
    .await?;

    Ok(row)
}

/// Records the outcome of a step.
///
/// A `None` output keeps the output that is already stored. Returns
/// [`StoreError::NotFound`] when the step was never created.
pub async fn set_step_result(
    tx: &mut TenantTx<'_>,
    run_id: RunId,
    step_index: i32,
    status: StepStatus,
    output: Option<Value>,
) -> Result<StepRow> {
    let tenant_id = tx.tenant_id();

    let row = sqlx::query_as::<_, StepRow>(
        "UPDATE run_steps
            SET status = $4, output = COALESCE($5, output)
          WHERE tenant_id = $1 AND run_id = $2 AND step_index = $3
         RETURNING *",
    )
    .bind(tenant_id.into_inner())
    .bind(run_id.into_inner())
    .bind(step_index)
    .bind(status.as_db())
    .bind(output)
    .fetch_optional(tx.conn())
    .await?;

    row.ok_or_else(|| StoreError::not_found("run step", format!("{run_id}/{step_index}")))
}
