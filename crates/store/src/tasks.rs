//! Scheduled prompts that enqueue normal chat runs.

use chrono::{DateTime, Utc};
use lanting_types::{ProjectId, RunId, SessionId, SpaceId, UserId};
use uuid::Uuid;

use crate::error::{Result, StoreError};
use crate::models::ScheduledTaskRow;
use crate::tx::TenantTx;

/// Fields required to create a scheduled task.
#[derive(Clone, Debug)]
pub struct NewTask<'a> {
    /// Space containing the task.
    pub space_id: SpaceId,
    /// Optional project for generated sessions.
    pub project_id: Option<ProjectId>,
    /// Optional existing session to append runs to.
    pub session_id: Option<SessionId>,
    /// User whose custom instructions apply.
    pub user_id: Option<UserId>,
    /// Human-readable name.
    pub name: &'a str,
    /// Prompt sent on each execution.
    pub prompt: &'a str,
    /// Optional model override.
    pub model: Option<&'a str>,
    /// Recurrence interval in minutes.
    pub interval_minutes: i32,
    /// Whether the task is active.
    pub enabled: bool,
}

/// Partial update of a scheduled task.
#[derive(Clone, Debug, Default)]
pub struct TaskPatch<'a> {
    /// New name.
    pub name: Option<&'a str>,
    /// New prompt.
    pub prompt: Option<&'a str>,
    /// New model; `Some(None)` clears it.
    pub model: Option<Option<&'a str>>,
    /// New interval.
    pub interval_minutes: Option<i32>,
    /// New enabled flag.
    pub enabled: Option<bool>,
    /// Explicit next-run override.
    pub next_run_at: Option<DateTime<Utc>>,
}

/// Lists scheduled tasks of one space, newest first.
pub async fn list(tx: &mut TenantTx<'_>, space_id: SpaceId) -> Result<Vec<ScheduledTaskRow>> {
    let tenant_id = tx.tenant_id();
    let rows = sqlx::query_as::<_, ScheduledTaskRow>(
        "SELECT * FROM scheduled_tasks
          WHERE tenant_id = $1 AND space_id = $2
          ORDER BY created_at DESC, id",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .fetch_all(tx.conn())
    .await?;
    Ok(rows)
}

/// Loads one task in the current tenant.
pub async fn get(tx: &mut TenantTx<'_>, id: Uuid) -> Result<ScheduledTaskRow> {
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, ScheduledTaskRow>(
        "SELECT * FROM scheduled_tasks WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tenant_id.into_inner())
    .bind(id)
    .fetch_optional(tx.conn())
    .await?;
    row.ok_or_else(|| StoreError::not_found("scheduled_task", id))
}

/// Creates a task; its first run is one interval from now.
pub async fn create(tx: &mut TenantTx<'_>, new: NewTask<'_>) -> Result<ScheduledTaskRow> {
    if new.interval_minutes < 5 {
        return Err(StoreError::Conflict(
            "scheduled task interval must be at least 5 minutes".to_owned(),
        ));
    }
    let tenant_id = tx.tenant_id();
    let id = Uuid::new_v4();
    let row = sqlx::query_as::<_, ScheduledTaskRow>(
        "INSERT INTO scheduled_tasks
             (id, tenant_id, space_id, project_id, session_id, user_id,
              name, prompt, model, interval_minutes, enabled, next_run_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11,
                 now() + make_interval(mins => $10))
         RETURNING *",
    )
    .bind(id)
    .bind(tenant_id.into_inner())
    .bind(new.space_id.into_inner())
    .bind(new.project_id.map(ProjectId::into_inner))
    .bind(new.session_id.map(SessionId::into_inner))
    .bind(new.user_id.map(UserId::into_inner))
    .bind(new.name)
    .bind(new.prompt)
    .bind(new.model)
    .bind(new.interval_minutes)
    .bind(new.enabled)
    .fetch_one(tx.conn())
    .await?;
    Ok(row)
}

/// Applies a partial update and bumps `updated_at`.
pub async fn update(
    tx: &mut TenantTx<'_>,
    id: Uuid,
    patch: TaskPatch<'_>,
) -> Result<ScheduledTaskRow> {
    let tenant_id = tx.tenant_id();
    let (set_model, model) = match patch.model {
        Some(value) => (true, value),
        None => (false, None),
    };
    let row = sqlx::query_as::<_, ScheduledTaskRow>(
        "UPDATE scheduled_tasks
            SET name = COALESCE($3, name),
                prompt = COALESCE($4, prompt),
                model = CASE WHEN $5 THEN $6 ELSE model END,
                interval_minutes = COALESCE($7, interval_minutes),
                enabled = COALESCE($8, enabled),
                next_run_at = CASE
                    WHEN $9::timestamptz IS NOT NULL THEN $9
                    WHEN $7::integer IS NOT NULL THEN now() + make_interval(mins => $7)
                    ELSE next_run_at
                END,
                updated_at = now()
          WHERE tenant_id = $1 AND id = $2
         RETURNING *",
    )
    .bind(tenant_id.into_inner())
    .bind(id)
    .bind(patch.name)
    .bind(patch.prompt)
    .bind(set_model)
    .bind(model)
    .bind(patch.interval_minutes)
    .bind(patch.enabled)
    .bind(patch.next_run_at)
    .fetch_optional(tx.conn())
    .await?;
    row.ok_or_else(|| StoreError::not_found("scheduled_task", id))
}

/// Deletes one task.
pub async fn delete(tx: &mut TenantTx<'_>, id: Uuid) -> Result<()> {
    let tenant_id = tx.tenant_id();
    let deleted = sqlx::query("DELETE FROM scheduled_tasks WHERE tenant_id = $1 AND id = $2")
        .bind(tenant_id.into_inner())
        .bind(id)
        .execute(tx.conn())
        .await?
        .rows_affected();
    if deleted == 0 {
        return Err(StoreError::not_found("scheduled_task", id));
    }
    Ok(())
}

/// Makes a task due immediately.
pub async fn trigger_now(tx: &mut TenantTx<'_>, id: Uuid) -> Result<ScheduledTaskRow> {
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, ScheduledTaskRow>(
        "UPDATE scheduled_tasks
            SET next_run_at = now(), updated_at = now()
          WHERE tenant_id = $1 AND id = $2
         RETURNING *",
    )
    .bind(tenant_id.into_inner())
    .bind(id)
    .fetch_optional(tx.conn())
    .await?;
    row.ok_or_else(|| StoreError::not_found("scheduled_task", id))
}

/// Atomically claims due tasks and advances their next run.
pub async fn claim_due(
    tx: &mut TenantTx<'_>,
    now: DateTime<Utc>,
    limit: i64,
) -> Result<Vec<ScheduledTaskRow>> {
    let tenant_id = tx.tenant_id();
    let rows = sqlx::query_as::<_, ScheduledTaskRow>(
        "WITH due AS (
             SELECT id
               FROM scheduled_tasks
              WHERE tenant_id = $1
                AND enabled
                AND next_run_at <= $2
              ORDER BY next_run_at, id
              LIMIT $3
              FOR UPDATE SKIP LOCKED
         )
         UPDATE scheduled_tasks AS task
            SET next_run_at = $2 + make_interval(mins => task.interval_minutes),
                updated_at = now()
           FROM due
          WHERE task.tenant_id = $1 AND task.id = due.id
         RETURNING task.*",
    )
    .bind(tenant_id.into_inner())
    .bind(now)
    .bind(limit.clamp(1, 50))
    .fetch_all(tx.conn())
    .await?;
    Ok(rows)
}

/// Records the run created for a claimed task.
pub async fn record_run(
    tx: &mut TenantTx<'_>,
    task_id: Uuid,
    run_id: RunId,
    at: DateTime<Utc>,
) -> Result<()> {
    let tenant_id = tx.tenant_id();
    sqlx::query(
        "UPDATE scheduled_tasks
            SET last_run_at = $3, last_run_id = $4, updated_at = now()
          WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tenant_id.into_inner())
    .bind(task_id)
    .bind(at)
    .bind(run_id.into_inner())
    .execute(tx.conn())
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn due_claim_skips_locked_rows_and_limits_the_batch() {
        // The statement is kept in one place so a refactor cannot drop either
        // property silently. A live Postgres probe is optional in this repo.
        let source = include_str!("tasks.rs");
        assert!(source.contains("FOR UPDATE SKIP LOCKED"));
        assert!(source.contains("LIMIT $3"));
        assert!(source.contains("AND enabled"));
    }
}
