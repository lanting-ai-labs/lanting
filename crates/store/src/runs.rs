//! Repository for `runs` and the append only event log.

use chrono::{DateTime, Utc};
use lanting_types::{EventSeq, RunEventKind, RunId, RunStatus, SessionId, SpaceId, UserId};
use serde_json::Value;
use uuid::Uuid;

use crate::error::{Result, StoreError};
use crate::models::{AgentId, RunRow, event_kind_tag, run_status_to_db};
use crate::tx::TenantTx;

/// Fields required to queue a run.
#[derive(Clone, Debug)]
pub struct NewRun<'a> {
    /// Session the run belongs to.
    pub session_id: SessionId,
    /// Parent run, for sub-runs.
    pub parent_run_id: Option<RunId>,
    /// Agent definition attached to a child run.
    pub agent_id: Option<AgentId>,
    /// User on whose behalf the run executes.
    pub created_by_user_id: Option<UserId>,
    /// Model identifier the run executes against.
    pub model: &'a str,
    /// Budget limits as JSON.
    pub budget: Option<Value>,
}

/// Creates a queued run in the tenant of `tx` and returns the stored row.
///
/// `space_id` is copied from the session inside the statement.
pub async fn create(tx: &mut TenantTx<'_>, new: NewRun<'_>) -> Result<RunRow> {
    let id = RunId::new(Uuid::new_v4());
    let tenant_id = tx.tenant_id();

    let row = sqlx::query_as::<_, RunRow>(
        "INSERT INTO runs
             (id, tenant_id, space_id, session_id, parent_run_id, agent_id,
              created_by_user_id, status, model, budget)
         SELECT $1, $2, s.space_id, s.id, $3, $4, $5, 'queued', $6,
                COALESCE($7::jsonb, '{}'::jsonb)
           FROM sessions AS s
          WHERE s.tenant_id = $2 AND s.id = $8
         RETURNING *",
    )
    .bind(id.into_inner())
    .bind(tenant_id.into_inner())
    .bind(new.parent_run_id.map(RunId::into_inner))
    .bind(new.agent_id.map(AgentId::into_inner))
    .bind(new.created_by_user_id.map(UserId::into_inner))
    .bind(new.model)
    .bind(new.budget)
    .bind(new.session_id.into_inner())
    .fetch_optional(tx.conn())
    .await?;

    let row = row.ok_or_else(|| StoreError::not_found("session", new.session_id))?;
    if let Some(agent_id) = new.agent_id {
        let listing_id = sqlx::query_scalar::<_, Uuid>(
            "UPDATE agent_listings AS listing
                SET run_count = listing.run_count + 1,
                    updated_at = now()
               FROM agents AS agent
              WHERE agent.tenant_id = $1
                AND agent.id = $2
                AND listing.id = agent.catalog_listing_id
             RETURNING listing.id",
        )
        .bind(tenant_id.into_inner())
        .bind(agent_id.into_inner())
        .fetch_optional(tx.conn())
        .await?;
        if let Some(listing_id) = listing_id {
            sqlx::query(
                "INSERT INTO agent_listing_metrics (listing_id, day, installs, runs)
                 VALUES ($1, (now() AT TIME ZONE 'UTC')::date, 0, 1)
                 ON CONFLICT (listing_id, day) DO UPDATE
                    SET runs = agent_listing_metrics.runs + 1",
            )
            .bind(listing_id)
            .execute(tx.conn())
            .await?;
        }
    }
    Ok(row)
}

/// Loads a run by id, or [`StoreError::NotFound`] when it does not exist in
/// this tenant.
pub async fn get(tx: &mut TenantTx<'_>, run_id: RunId) -> Result<RunRow> {
    let tenant_id = tx.tenant_id();

    let row = sqlx::query_as::<_, RunRow>("SELECT * FROM runs WHERE tenant_id = $1 AND id = $2")
        .bind(tenant_id.into_inner())
        .bind(run_id.into_inner())
        .fetch_optional(tx.conn())
        .await?;

    row.ok_or_else(|| StoreError::not_found("run", run_id))
}

/// Associates a freshly queued run with the goal step it advances.
pub async fn bind_goal(
    tx: &mut TenantTx<'_>,
    run_id: RunId,
    goal_id: Uuid,
    goal_step_id: Uuid,
) -> Result<RunRow> {
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, RunRow>(
        "UPDATE runs
            SET goal_id = $3, goal_step_id = $4
          WHERE tenant_id = $1 AND id = $2
         RETURNING *",
    )
    .bind(tenant_id.into_inner())
    .bind(run_id.into_inner())
    .bind(goal_id)
    .bind(goal_step_id)
    .fetch_optional(tx.conn())
    .await?;
    row.ok_or_else(|| StoreError::not_found("run", run_id))
}

/// Lists recent runs of one user in a space, newest first.
pub async fn list_recent_for_space(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    user_id: UserId,
    limit: i64,
) -> Result<Vec<RunRow>> {
    let tenant_id = tx.tenant_id();
    let rows = sqlx::query_as::<_, RunRow>(
        "SELECT *
           FROM runs
          WHERE tenant_id = $1
            AND space_id = $2
            AND created_by_user_id = $3
          ORDER BY created_at DESC, id DESC
          LIMIT $4",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(user_id.into_inner())
    .bind(limit.clamp(1, 200))
    .fetch_all(tx.conn())
    .await?;
    Ok(rows)
}

/// Moves a run to `status`.
///
/// `started_at` is stamped the first time the run leaves `queued`, and
/// `finished_at` is stamped when it reaches a terminal status. A `None` error
/// keeps the error that is already stored.
pub async fn set_status(
    tx: &mut TenantTx<'_>,
    run_id: RunId,
    status: RunStatus,
    error: Option<Value>,
) -> Result<RunRow> {
    let tenant_id = tx.tenant_id();

    let row = sqlx::query_as::<_, RunRow>(
        "UPDATE runs
            SET status = $3,
                error = COALESCE($4, error),
                started_at = CASE
                    WHEN $3 <> 'queued' THEN COALESCE(started_at, now())
                    ELSE started_at
                END,
                finished_at = CASE
                    WHEN $3 IN ('completed', 'failed', 'cancelled') THEN COALESCE(finished_at, now())
                    ELSE NULL
                END
          WHERE tenant_id = $1 AND id = $2
         RETURNING *",
    )
    .bind(tenant_id.into_inner())
    .bind(run_id.into_inner())
    .bind(run_status_to_db(status))
    .bind(error)
    .fetch_optional(tx.conn())
    .await?;

    row.ok_or_else(|| StoreError::not_found("run", run_id))
}

/// Atomically claims the oldest queued run of the tenant.
///
/// The row is locked with `FOR UPDATE SKIP LOCKED`, so concurrent workers of
/// the same tenant never claim the same run, and the run is moved to
/// `streaming` in the same statement.
pub async fn claim_next(tx: &mut TenantTx<'_>) -> Result<Option<RunRow>> {
    let tenant_id = tx.tenant_id();

    let row = sqlx::query_as::<_, RunRow>(
        "WITH next AS (
             SELECT id
               FROM runs
              WHERE tenant_id = $1 AND status = 'queued'
              ORDER BY created_at, id
              LIMIT 1
              FOR UPDATE SKIP LOCKED
         )
         UPDATE runs AS r
            SET status = 'streaming',
                started_at = COALESCE(r.started_at, now())
           FROM next
          WHERE r.tenant_id = $1 AND r.id = next.id
         RETURNING r.*",
    )
    .bind(tenant_id.into_inner())
    .fetch_optional(tx.conn())
    .await?;

    Ok(row)
}

/// SQL for claiming the oldest queued run whose space is still under quota.
///
/// The quota count is evaluated per candidate run's space in the same
/// statement, so a tenant with multiple spaces cannot let one exhausted space
/// block or consume another space's quota.
pub const CLAIM_NEXT_WITH_QUOTA_SQL: &str = "
WITH queued AS (
    SELECT r.id,
           r.space_id,
           r.created_by_user_id,
           r.created_at,
           COALESCE(s.run_quota_per_day::bigint, $4::bigint) AS quota_per_day,
           COALESCE(s.member_run_quota_per_day::bigint, 0) AS member_quota_per_day,
           (
               SELECT COUNT(DISTINCT u.run_id)::bigint
                 FROM usage_records AS u
                WHERE u.tenant_id = r.tenant_id
                  AND u.space_id = r.space_id
                  AND u.created_at >= $2
                  AND u.created_at < $3
           ) AS used_today,
           CASE
               WHEN r.created_by_user_id IS NULL THEN 0
               ELSE (
                   SELECT COUNT(DISTINCT u.run_id)::bigint
                     FROM usage_records AS u
                     JOIN runs AS member_run
                       ON member_run.tenant_id = u.tenant_id
                      AND member_run.id = u.run_id
                    WHERE u.tenant_id = r.tenant_id
                      AND u.space_id = r.space_id
                      AND member_run.created_by_user_id = r.created_by_user_id
                      AND u.created_at >= $2
                      AND u.created_at < $3
               )
           END AS member_used_today
      FROM runs AS r
      LEFT JOIN space_settings AS s
        ON s.tenant_id = r.tenant_id AND s.space_id = r.space_id
     WHERE r.tenant_id = $1
       AND r.status = 'queued'
     ORDER BY r.created_at, r.id
     FOR UPDATE OF r SKIP LOCKED
),
eligible AS (
    SELECT id
      FROM queued
     WHERE (quota_per_day = 0 OR used_today < quota_per_day)
       AND (
           member_quota_per_day = 0
           OR created_by_user_id IS NULL
           OR member_used_today < member_quota_per_day
       )
     ORDER BY created_at, id
     LIMIT 1
)
UPDATE runs AS r
   SET status = 'streaming',
       started_at = COALESCE(r.started_at, now())
  FROM eligible
 WHERE r.tenant_id = $1 AND r.id = eligible.id
RETURNING r.*
";

/// Claims the oldest eligible queued run, enforcing the per-space daily quota
/// atomically before the run leaves `queued`.
pub async fn claim_next_with_quota(
    tx: &mut TenantTx<'_>,
    from: DateTime<Utc>,
    to: DateTime<Utc>,
    max_runs_per_day: i64,
) -> Result<Option<RunRow>> {
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, RunRow>(CLAIM_NEXT_WITH_QUOTA_SQL)
        .bind(tenant_id.into_inner())
        .bind(from)
        .bind(to)
        .bind(max_runs_per_day.max(0))
        .fetch_optional(tx.conn())
        .await?;
    Ok(row)
}

/// Appends an event to the log of a run and returns its sequence number.
///
/// The run row is locked first, which serialises concurrent appends on the
/// same run, so `coalesce(max(seq), 0) + 1` cannot interleave. The unique
/// constraint on `run_events (run_id, seq)` is the second line of defence and
/// surfaces as [`StoreError::Conflict`].
pub async fn append_event(
    tx: &mut TenantTx<'_>,
    run_id: RunId,
    kind: &RunEventKind,
) -> Result<EventSeq> {
    let tenant_id = tx.tenant_id();

    let locked: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM runs WHERE tenant_id = $1 AND id = $2 FOR UPDATE")
            .bind(tenant_id.into_inner())
            .bind(run_id.into_inner())
            .fetch_optional(tx.conn())
            .await?;
    if locked.is_none() {
        return Err(StoreError::not_found("run", run_id));
    }

    let payload = serde_json::to_value(kind)?;
    let tag = event_kind_tag(&payload);

    let seq: i64 = sqlx::query_scalar(
        "SELECT COALESCE(MAX(seq), 0) + 1
           FROM run_events
          WHERE tenant_id = $1 AND run_id = $2",
    )
    .bind(tenant_id.into_inner())
    .bind(run_id.into_inner())
    .fetch_one(tx.conn())
    .await?;

    sqlx::query(
        "INSERT INTO run_events (tenant_id, run_id, seq, kind, payload)
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(tenant_id.into_inner())
    .bind(run_id.into_inner())
    .bind(seq)
    .bind(tag)
    .bind(payload)
    .execute(tx.conn())
    .await?;

    Ok(EventSeq::new(seq))
}

/// Cancels all non-terminal descendants of `parent_run_id` and returns their ids.
pub async fn cancel_descendants(tx: &mut TenantTx<'_>, parent_run_id: RunId) -> Result<Vec<RunId>> {
    let tenant_id = tx.tenant_id();
    let rows: Vec<Uuid> = sqlx::query_scalar(
        "WITH RECURSIVE descendants AS (
             SELECT id
               FROM runs
              WHERE tenant_id = $1 AND parent_run_id = $2
             UNION ALL
             SELECT r.id
               FROM runs AS r
               JOIN descendants AS d ON r.parent_run_id = d.id
              WHERE r.tenant_id = $1
         )
         UPDATE runs
            SET status = 'cancelled',
                error = '{\"code\":\"cancelled\"}'::jsonb,
                finished_at = COALESCE(finished_at, now())
          WHERE tenant_id = $1
            AND id IN (SELECT id FROM descendants)
            AND status IN ('queued', 'streaming', 'tool_call', 'waiting_approval')
         RETURNING id",
    )
    .bind(tenant_id.into_inner())
    .bind(parent_run_id.into_inner())
    .fetch_all(tx.conn())
    .await?;
    Ok(rows.into_iter().map(RunId::new).collect())
}

/// Returns the root run and all descendants, ordered by creation time.
pub async fn tree(tx: &mut TenantTx<'_>, root_run_id: RunId) -> Result<Vec<RunRow>> {
    let tenant_id = tx.tenant_id();
    let rows = sqlx::query_as::<_, RunRow>(
        "WITH RECURSIVE tree AS (
             SELECT *
               FROM runs
              WHERE tenant_id = $1 AND id = $2
             UNION ALL
             SELECT child.*
               FROM runs AS child
               JOIN tree AS parent ON child.parent_run_id = parent.id
              WHERE child.tenant_id = $1
         )
         SELECT * FROM tree
         ORDER BY created_at, id",
    )
    .bind(tenant_id.into_inner())
    .bind(root_run_id.into_inner())
    .fetch_all(tx.conn())
    .await?;
    if rows.is_empty() {
        return Err(StoreError::not_found("run", root_run_id));
    }
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::CLAIM_NEXT_WITH_QUOTA_SQL;

    #[test]
    fn quota_claim_counts_usage_for_each_candidates_own_space() {
        assert!(CLAIM_NEXT_WITH_QUOTA_SQL.contains("u.space_id = r.space_id"));
        assert!(CLAIM_NEXT_WITH_QUOTA_SQL.contains("FOR UPDATE OF r SKIP LOCKED"));
        assert!(CLAIM_NEXT_WITH_QUOTA_SQL.contains("used_today < quota_per_day"));
        assert!(CLAIM_NEXT_WITH_QUOTA_SQL.contains("s.run_quota_per_day"));
        assert!(CLAIM_NEXT_WITH_QUOTA_SQL.contains("s.member_run_quota_per_day"));
        assert!(CLAIM_NEXT_WITH_QUOTA_SQL.contains("member_used_today < member_quota_per_day"));
    }
}
