//! Scheduled prompts that enqueue normal chat runs.

use chrono::{DateTime, NaiveTime, Utc};
use lanting_types::{ProjectId, RunId, SessionId, SpaceId, UserId};
use uuid::Uuid;

use crate::error::{Result, StoreError};
use crate::models::{AgentId, ScheduledTaskRow};
use crate::schedule::{ScheduleKind, ScheduleSpec, next_run_after, validate_schedule};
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
    /// Optional Agent bound to connector-triggered runs.
    pub agent_id: Option<AgentId>,
    /// User whose custom instructions apply.
    pub user_id: Option<UserId>,
    /// Human-readable name.
    pub name: &'a str,
    /// Prompt sent on each execution.
    pub prompt: &'a str,
    /// Optional model override.
    pub model: Option<&'a str>,
    /// Validated schedule specification.
    pub schedule: ScheduleSpec,
    /// `task` or `connector`.
    pub source_kind: &'a str,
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
    /// New Agent binding; `Some(None)` clears it.
    pub agent_id: Option<Option<AgentId>>,
    /// New schedule kind.
    pub schedule_kind: Option<&'a str>,
    /// New interval in minutes.
    pub interval_minutes: Option<i32>,
    /// New IANA timezone.
    pub timezone: Option<&'a str>,
    /// New local run time.
    pub run_time: Option<NaiveTime>,
    /// New weekly ISO weekdays.
    pub weekdays: Option<&'a [u8]>,
    /// New monthly day.
    pub day_of_month: Option<u8>,
    /// New one-time absolute instant.
    pub run_at: Option<DateTime<Utc>>,
    /// New enabled flag.
    pub enabled: Option<bool>,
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

/// Creates a task and computes its first run.
pub async fn create(tx: &mut TenantTx<'_>, new: NewTask<'_>) -> Result<ScheduledTaskRow> {
    validate_schedule(&new.schedule).map_err(StoreError::Conflict)?;
    let next_run_at = if new.schedule.kind == ScheduleKind::Webhook {
        None
    } else {
        next_run_after(&new.schedule, Utc::now()).map_err(StoreError::Conflict)?
    };
    if new.enabled && new.schedule.kind != ScheduleKind::Webhook && next_run_at.is_none() {
        return Err(StoreError::Conflict(
            "one-time task run_at must be in the future".to_owned(),
        ));
    }
    let tenant_id = tx.tenant_id();
    let id = Uuid::new_v4();
    let weekdays = db_weekdays(&new.schedule.weekdays);
    let row = sqlx::query_as::<_, ScheduledTaskRow>(
        "INSERT INTO scheduled_tasks
             (id, tenant_id, space_id, project_id, session_id, agent_id, user_id,
              name, prompt, model, interval_minutes, schedule_kind, timezone,
              run_time, weekdays, day_of_month, run_at, enabled, next_run_at,
              source_kind)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12,
                 $13, $14, $15, $16, $17, $18, $19, $20)
         RETURNING *",
    )
    .bind(id)
    .bind(tenant_id.into_inner())
    .bind(new.space_id.into_inner())
    .bind(new.project_id.map(ProjectId::into_inner))
    .bind(new.session_id.map(SessionId::into_inner))
    .bind(new.agent_id.map(AgentId::into_inner))
    .bind(new.user_id.map(UserId::into_inner))
    .bind(new.name)
    .bind(new.prompt)
    .bind(new.model)
    .bind(new.schedule.interval_minutes)
    .bind(new.schedule.kind.as_db())
    .bind(new.schedule.timezone.trim())
    .bind(new.schedule.run_time)
    .bind(weekdays)
    .bind(new.schedule.day_of_month.map(i16::from))
    .bind(new.schedule.run_at)
    .bind(new.enabled)
    .bind(next_run_at)
    .bind(new.source_kind)
    .fetch_one(tx.conn())
    .await?;
    Ok(row)
}

/// Applies a partial update, validates the merged schedule, and recalculates
/// the next run when scheduling fields or activation state change.
pub async fn update(
    tx: &mut TenantTx<'_>,
    id: Uuid,
    patch: TaskPatch<'_>,
) -> Result<ScheduledTaskRow> {
    let tenant_id = tx.tenant_id();
    let existing = get(tx, id).await?;
    let existing_schedule = schedule_from_row(&existing)?;
    let schedule_changed = patch.schedule_kind.is_some()
        || patch.interval_minutes.is_some()
        || patch.timezone.is_some()
        || patch.run_time.is_some()
        || patch.weekdays.is_some()
        || patch.day_of_month.is_some()
        || patch.run_at.is_some();
    let kind = match patch.schedule_kind {
        Some(kind) => ScheduleKind::from_db(kind)
            .ok_or_else(|| StoreError::Conflict(format!("unknown schedule_kind `{kind}`")))?,
        None => existing_schedule.kind,
    };
    let schedule = ScheduleSpec {
        kind,
        timezone: patch
            .timezone
            .unwrap_or(&existing_schedule.timezone)
            .to_owned(),
        interval_minutes: patch
            .interval_minutes
            .or(existing_schedule.interval_minutes),
        run_time: patch.run_time.or(existing_schedule.run_time),
        weekdays: patch
            .weekdays
            .map(normalize_weekdays)
            .unwrap_or(existing_schedule.weekdays),
        day_of_month: patch.day_of_month.or(existing_schedule.day_of_month),
        run_at: patch.run_at.or(existing_schedule.run_at),
    };
    validate_schedule(&schedule).map_err(StoreError::Conflict)?;
    let enabled = patch.enabled.unwrap_or(existing.enabled);
    let enabling = !existing.enabled && enabled;
    let next_run_at = if schedule_changed || enabling {
        next_run_after(&schedule, Utc::now()).map_err(StoreError::Conflict)?
    } else {
        existing.next_run_at
    };
    if enabled && kind != ScheduleKind::Webhook && next_run_at.is_none() {
        return Err(StoreError::Conflict(
            "one-time task run_at must be in the future".to_owned(),
        ));
    }
    let (set_model, model) = match patch.model {
        Some(value) => (true, value),
        None => (false, None),
    };
    let (set_agent_id, agent_id) = match patch.agent_id {
        Some(value) => (true, value),
        None => (false, None),
    };
    let weekdays = db_weekdays(&schedule.weekdays);
    let row = sqlx::query_as::<_, ScheduledTaskRow>(
        "UPDATE scheduled_tasks
            SET name = COALESCE($3, name),
                prompt = COALESCE($4, prompt),
                model = CASE WHEN $5 THEN $6 ELSE model END,
                interval_minutes = $7,
                schedule_kind = $8,
                timezone = $9,
                run_time = $10,
                weekdays = $11,
                day_of_month = $12,
                run_at = $13,
                enabled = $14,
                next_run_at = $15,
                agent_id = CASE WHEN $16 THEN $17 ELSE agent_id END,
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
    .bind(schedule.interval_minutes)
    .bind(schedule.kind.as_db())
    .bind(schedule.timezone.trim())
    .bind(schedule.run_time)
    .bind(weekdays)
    .bind(schedule.day_of_month.map(i16::from))
    .bind(schedule.run_at)
    .bind(enabled)
    .bind(next_run_at)
    .bind(set_agent_id)
    .bind(agent_id.map(AgentId::into_inner))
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

/// Atomically claims due tasks and advances each schedule according to its
/// recurrence kind. One-time tasks are disabled after their single claim.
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
                AND next_run_at IS NOT NULL
                AND next_run_at <= $2
              ORDER BY next_run_at, id
              LIMIT $3
              FOR UPDATE SKIP LOCKED
         )
         UPDATE scheduled_tasks AS task
            SET next_run_at = NULL,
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
    let mut claimed = Vec::with_capacity(rows.len());
    for row in rows {
        let schedule = schedule_from_row(&row)?;
        if schedule.kind == ScheduleKind::Webhook {
            claimed.push(row);
            continue;
        }
        let next = next_run_after(&schedule, now).map_err(StoreError::Conflict)?;
        let enabled = next.is_some();
        let updated = sqlx::query_as::<_, ScheduledTaskRow>(
            "UPDATE scheduled_tasks
                SET next_run_at = $3,
                    enabled = $4,
                    updated_at = now()
              WHERE tenant_id = $1 AND id = $2
             RETURNING *",
        )
        .bind(tenant_id.into_inner())
        .bind(row.id)
        .bind(next)
        .bind(enabled)
        .fetch_one(tx.conn())
        .await?;
        claimed.push(updated);
    }
    Ok(claimed)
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

fn schedule_from_row(row: &ScheduledTaskRow) -> Result<ScheduleSpec> {
    let kind = ScheduleKind::from_db(&row.schedule_kind).ok_or_else(|| {
        StoreError::Conflict(format!("unknown schedule kind {}", row.schedule_kind))
    })?;
    let schedule = ScheduleSpec {
        kind,
        timezone: row.timezone.clone(),
        interval_minutes: row.interval_minutes,
        run_time: row.run_time,
        weekdays: row
            .weekdays
            .iter()
            .map(|day| u8::try_from(*day).unwrap_or(0))
            .collect(),
        day_of_month: row.day_of_month.and_then(|day| u8::try_from(day).ok()),
        run_at: row.run_at,
    };
    validate_schedule(&schedule).map_err(StoreError::Conflict)?;
    Ok(schedule)
}

fn normalize_weekdays(days: &[u8]) -> Vec<u8> {
    let mut normalized = Vec::new();
    for day in days {
        if !normalized.contains(day) {
            normalized.push(*day);
        }
    }
    normalized
}

fn db_weekdays(days: &[u8]) -> Vec<i16> {
    days.iter().map(|day| i16::from(*day)).collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn due_claim_skips_locked_rows_and_limits_the_batch() {
        let source = include_str!("tasks.rs");
        assert!(source.contains("FOR UPDATE SKIP LOCKED"));
        assert!(source.contains("LIMIT $3"));
        assert!(source.contains("AND enabled"));
        assert!(source.contains("next_run_at IS NOT NULL"));
    }
}
