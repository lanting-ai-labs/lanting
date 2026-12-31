//! Editable plans produced in plan mode.

use lanting_types::{RunId, SessionId, SpaceId, UserId};
use uuid::Uuid;

use crate::error::{Result, StoreError};
use crate::models::{PlanRow, PlanStepRow};
use crate::runs;
use crate::tx::TenantTx;

/// One editable step in a plan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlanStepInput {
    pub title: String,
    pub detail: String,
    pub completion_criteria: String,
    pub checkpoint: bool,
}

/// Complete editable content of a plan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlanInput {
    pub title: String,
    pub objective: String,
    pub assumptions: Vec<String>,
    pub steps: Vec<PlanStepInput>,
}

/// Lists plans for one conversation, newest first.
pub async fn list_for_session(
    tx: &mut TenantTx<'_>,
    session_id: SessionId,
) -> Result<Vec<PlanRow>> {
    let tenant_id = tx.tenant_id();
    let rows = sqlx::query_as::<_, PlanRow>(
        "SELECT * FROM plans
          WHERE tenant_id = $1 AND session_id = $2
          ORDER BY updated_at DESC, id",
    )
    .bind(tenant_id.into_inner())
    .bind(session_id.into_inner())
    .fetch_all(tx.conn())
    .await?;
    Ok(rows)
}

/// Loads one plan.
pub async fn get(tx: &mut TenantTx<'_>, plan_id: Uuid) -> Result<PlanRow> {
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, PlanRow>("SELECT * FROM plans WHERE tenant_id = $1 AND id = $2")
        .bind(tenant_id.into_inner())
        .bind(plan_id)
        .fetch_optional(tx.conn())
        .await?;
    row.ok_or_else(|| StoreError::not_found("plan", plan_id))
}

/// Lists the ordered steps of a plan.
pub async fn steps(tx: &mut TenantTx<'_>, plan_id: Uuid) -> Result<Vec<PlanStepRow>> {
    let tenant_id = tx.tenant_id();
    let rows = sqlx::query_as::<_, PlanStepRow>(
        "SELECT * FROM plan_steps
          WHERE tenant_id = $1 AND plan_id = $2
          ORDER BY position, id",
    )
    .bind(tenant_id.into_inner())
    .bind(plan_id)
    .fetch_all(tx.conn())
    .await?;
    Ok(rows)
}

fn validate(input: &PlanInput) -> Result<()> {
    if input.title.trim().is_empty() || input.title.chars().count() > 160 {
        return Err(StoreError::Conflict(
            "plan title must be 1..=160 characters".to_owned(),
        ));
    }
    if input.objective.chars().count() > 8000 {
        return Err(StoreError::Conflict(
            "plan objective must be at most 8000 characters".to_owned(),
        ));
    }
    if input.steps.is_empty() || input.steps.len() > 40 {
        return Err(StoreError::Conflict(
            "a plan must contain 1..=40 steps".to_owned(),
        ));
    }
    for step in &input.steps {
        if step.title.trim().is_empty() || step.title.chars().count() > 240 {
            return Err(StoreError::Conflict(
                "plan step title must be 1..=240 characters".to_owned(),
            ));
        }
        if step.detail.chars().count() > 8000 || step.completion_criteria.chars().count() > 4000 {
            return Err(StoreError::Conflict(
                "plan step content is too long".to_owned(),
            ));
        }
    }
    Ok(())
}

async fn replace_steps(
    tx: &mut TenantTx<'_>,
    plan: &PlanRow,
    steps: &[PlanStepInput],
) -> Result<()> {
    sqlx::query("DELETE FROM plan_steps WHERE tenant_id = $1 AND plan_id = $2")
        .bind(plan.tenant_id.into_inner())
        .bind(plan.id)
        .execute(tx.conn())
        .await?;
    for (position, step) in steps.iter().enumerate() {
        sqlx::query(
            "INSERT INTO plan_steps
                (id, tenant_id, space_id, plan_id, position, title, detail,
                 completion_criteria, checkpoint)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
        )
        .bind(Uuid::new_v4())
        .bind(plan.tenant_id.into_inner())
        .bind(plan.space_id.into_inner())
        .bind(plan.id)
        .bind(i32::try_from(position).unwrap_or(i32::MAX))
        .bind(step.title.trim())
        .bind(step.detail.trim())
        .bind(step.completion_criteria.trim())
        .bind(step.checkpoint)
        .execute(tx.conn())
        .await?;
    }
    Ok(())
}

/// Creates or replaces the current draft produced by a plan-mode run.
///
/// A conversation keeps one active draft. Repeated plan turns converge on that
/// row instead of leaving a trail of nearly identical proposals.
pub async fn save_for_run(
    tx: &mut TenantTx<'_>,
    run_id: RunId,
    input: &PlanInput,
) -> Result<(PlanRow, Vec<PlanStepRow>)> {
    validate(input)?;
    let run = runs::get(tx, run_id).await?;
    let tenant_id = tx.tenant_id();
    let existing = sqlx::query_as::<_, PlanRow>(
        "SELECT * FROM plans
          WHERE tenant_id = $1
            AND session_id = $2
            AND status = 'draft'
          ORDER BY updated_at DESC, id
          LIMIT 1
          FOR UPDATE",
    )
    .bind(tenant_id.into_inner())
    .bind(run.session_id.into_inner())
    .fetch_optional(tx.conn())
    .await?;

    let plan = if let Some(existing) = existing {
        sqlx::query_as::<_, PlanRow>(
            "UPDATE plans
                SET source_run_id = $3,
                    created_by_user_id = COALESCE($4, created_by_user_id),
                    title = $5,
                    objective = $6,
                    assumptions = $7,
                    version = version + 1,
                    updated_at = now()
              WHERE tenant_id = $1 AND id = $2
              RETURNING *",
        )
        .bind(tenant_id.into_inner())
        .bind(existing.id)
        .bind(run_id.into_inner())
        .bind(run.created_by_user_id.map(UserId::into_inner))
        .bind(input.title.trim())
        .bind(input.objective.trim())
        .bind(serde_json::json!(input.assumptions))
        .fetch_one(tx.conn())
        .await?
    } else {
        sqlx::query_as::<_, PlanRow>(
            "INSERT INTO plans
                (id, tenant_id, space_id, session_id, source_run_id,
                 created_by_user_id, title, objective, assumptions)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
             RETURNING *",
        )
        .bind(Uuid::new_v4())
        .bind(tenant_id.into_inner())
        .bind(run.space_id.into_inner())
        .bind(run.session_id.into_inner())
        .bind(run_id.into_inner())
        .bind(run.created_by_user_id.map(UserId::into_inner))
        .bind(input.title.trim())
        .bind(input.objective.trim())
        .bind(serde_json::json!(input.assumptions))
        .fetch_one(tx.conn())
        .await?
    };
    replace_steps(tx, &plan, &input.steps).await?;
    let stored_steps = steps(tx, plan.id).await?;
    Ok((plan, stored_steps))
}

/// Replaces an editable draft from the plan panel.
pub async fn update_draft(
    tx: &mut TenantTx<'_>,
    plan_id: Uuid,
    input: &PlanInput,
) -> Result<(PlanRow, Vec<PlanStepRow>)> {
    validate(input)?;
    let current = get(tx, plan_id).await?;
    if current.status != "draft" {
        return Err(StoreError::Conflict(
            "a confirmed plan is an immutable snapshot".to_owned(),
        ));
    }
    let plan = sqlx::query_as::<_, PlanRow>(
        "UPDATE plans
            SET title = $3,
                objective = $4,
                assumptions = $5,
                version = version + 1,
                updated_at = now()
          WHERE tenant_id = $1 AND id = $2
          RETURNING *",
    )
    .bind(current.tenant_id.into_inner())
    .bind(current.id)
    .bind(input.title.trim())
    .bind(input.objective.trim())
    .bind(serde_json::json!(input.assumptions))
    .fetch_one(tx.conn())
    .await?;
    replace_steps(tx, &plan, &input.steps).await?;
    let stored_steps = steps(tx, plan.id).await?;
    Ok((plan, stored_steps))
}

/// Locks a draft as the immutable snapshot that a goal may reference.
pub async fn confirm(tx: &mut TenantTx<'_>, plan_id: Uuid) -> Result<PlanRow> {
    let current = get(tx, plan_id).await?;
    if current.status == "confirmed" {
        return Ok(current);
    }
    let row = sqlx::query_as::<_, PlanRow>(
        "UPDATE plans
            SET status = 'confirmed', confirmed_at = now(), updated_at = now()
          WHERE tenant_id = $1 AND id = $2 AND status = 'draft'
          RETURNING *",
    )
    .bind(current.tenant_id.into_inner())
    .bind(current.id)
    .fetch_optional(tx.conn())
    .await?;
    row.ok_or_else(|| StoreError::Conflict("plan changed before confirmation".to_owned()))
}

/// Returns the space owning a plan, used to enforce request routing.
pub fn plan_space(plan: &PlanRow) -> SpaceId {
    plan.space_id
}
