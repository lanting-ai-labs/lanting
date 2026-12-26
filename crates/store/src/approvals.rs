//! Repository for durable tool-call approvals.

use lanting_types::{RunId, SpaceId, UserId};
use serde_json::Value;
use uuid::Uuid;

use crate::error::{Result, StoreError};
use crate::models::{ApprovalId, ApprovalRow, ApprovalStatus};
use crate::tx::TenantTx;

/// Fields required to create a pending approval.
#[derive(Clone, Debug)]
pub struct NewApproval {
    /// Space of the run.
    pub space_id: SpaceId,
    /// Run that requested the tool call.
    pub run_id: RunId,
    /// Provider-assigned tool call id.
    pub tool_call_id: String,
    /// Tool name.
    pub tool_name: String,
    /// Tool arguments.
    pub args: Value,
}

/// Creates a pending approval, returning the existing row on duplicate call id.
pub async fn create_pending(tx: &mut TenantTx<'_>, new: NewApproval) -> Result<ApprovalRow> {
    let id = ApprovalId::new(Uuid::new_v4());
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, ApprovalRow>(
        "INSERT INTO tool_approvals
             (id, tenant_id, space_id, run_id, tool_call_id, tool_name, args)
         VALUES ($1, $2, $3, $4, $5, $6, $7)
         ON CONFLICT (tenant_id, run_id, tool_call_id) DO UPDATE
             SET tool_call_id = EXCLUDED.tool_call_id
         RETURNING *",
    )
    .bind(id.into_inner())
    .bind(tenant_id.into_inner())
    .bind(new.space_id.into_inner())
    .bind(new.run_id.into_inner())
    .bind(new.tool_call_id)
    .bind(new.tool_name)
    .bind(new.args)
    .fetch_one(tx.conn())
    .await?;
    Ok(row)
}

/// Lists all approvals of a run, oldest first.
pub async fn list_by_run(tx: &mut TenantTx<'_>, run_id: RunId) -> Result<Vec<ApprovalRow>> {
    let tenant_id = tx.tenant_id();
    let rows = sqlx::query_as::<_, ApprovalRow>(
        "SELECT * FROM tool_approvals
          WHERE tenant_id = $1 AND run_id = $2
          ORDER BY created_at, id",
    )
    .bind(tenant_id.into_inner())
    .bind(run_id.into_inner())
    .fetch_all(tx.conn())
    .await?;
    Ok(rows)
}

/// Loads one approval.
pub async fn get(tx: &mut TenantTx<'_>, id: ApprovalId) -> Result<ApprovalRow> {
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, ApprovalRow>(
        "SELECT * FROM tool_approvals WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tenant_id.into_inner())
    .bind(id.into_inner())
    .fetch_optional(tx.conn())
    .await?;
    row.ok_or_else(|| StoreError::not_found("approval", id))
}

/// Records a decision for a pending approval.
pub async fn decide(
    tx: &mut TenantTx<'_>,
    id: ApprovalId,
    status: ApprovalStatus,
    decided_by: UserId,
) -> Result<ApprovalRow> {
    if status == ApprovalStatus::Pending {
        return Err(StoreError::Conflict(
            "approval decision must be approved or denied".to_owned(),
        ));
    }
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, ApprovalRow>(
        "UPDATE tool_approvals
            SET status = $3, decided_by = $4, decided_at = now()
          WHERE tenant_id = $1 AND id = $2 AND status = 'pending'
         RETURNING *",
    )
    .bind(tenant_id.into_inner())
    .bind(id.into_inner())
    .bind(status.as_db())
    .bind(decided_by.into_inner())
    .fetch_optional(tx.conn())
    .await?;
    row.ok_or_else(|| StoreError::not_found("approval", id))
}

/// Returns the current status of one tool call, when an approval exists.
pub async fn status_for_call(
    tx: &mut TenantTx<'_>,
    run_id: RunId,
    tool_call_id: &str,
) -> Result<Option<ApprovalStatus>> {
    let tenant_id = tx.tenant_id();
    let raw: Option<String> = sqlx::query_scalar(
        "SELECT status FROM tool_approvals
          WHERE tenant_id = $1 AND run_id = $2 AND tool_call_id = $3",
    )
    .bind(tenant_id.into_inner())
    .bind(run_id.into_inner())
    .bind(tool_call_id)
    .fetch_optional(tx.conn())
    .await?;
    Ok(raw.as_deref().and_then(ApprovalStatus::from_db))
}
