//! Durable goals, ordered steps, evidence, and automatic continuation.

use chrono::Utc;
use lanting_types::{RunId, RunStatus, SessionId, UserId};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::error::{Result, StoreError};
use crate::models::{AgentId, GoalEventRow, GoalRow, GoalStepRow, PlanRow, RunRow};
use crate::tx::TenantTx;
use crate::{notifications, plans, runs};

/// One proposed step in a goal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GoalStepInput {
    pub title: String,
    pub detail: String,
    pub completion_criteria: String,
    pub checkpoint: bool,
}

/// Complete goal proposal supplied by the model or the editor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GoalInput {
    pub title: String,
    pub objective: String,
    pub completion_criteria: String,
    pub steps: Vec<GoalStepInput>,
}

/// Resolved run settings used when a goal starts or resumes.
#[derive(Clone, Debug)]
pub struct GoalRunConfig {
    pub model: String,
    pub budget: Value,
    pub agent_id: Option<AgentId>,
    pub actor_user_id: Option<UserId>,
}

/// A goal and the step selected for the next run.
#[derive(Clone, Debug)]
pub struct PreparedGoalRun {
    pub goal: GoalRow,
    pub step: GoalStepRow,
}

fn validate(input: &GoalInput) -> Result<()> {
    if input.title.trim().is_empty() || input.title.chars().count() > 160 {
        return Err(StoreError::Conflict(
            "goal title must be 1..=160 characters".to_owned(),
        ));
    }
    if input.objective.chars().count() > 8000 || input.completion_criteria.chars().count() > 4000 {
        return Err(StoreError::Conflict("goal content is too long".to_owned()));
    }
    if input.steps.is_empty() || input.steps.len() > 40 {
        return Err(StoreError::Conflict(
            "a goal must contain 1..=40 steps".to_owned(),
        ));
    }
    for step in &input.steps {
        if step.title.trim().is_empty() || step.title.chars().count() > 240 {
            return Err(StoreError::Conflict(
                "goal step title must be 1..=240 characters".to_owned(),
            ));
        }
        if step.detail.chars().count() > 8000 || step.completion_criteria.chars().count() > 4000 {
            return Err(StoreError::Conflict(
                "goal step content is too long".to_owned(),
            ));
        }
    }
    Ok(())
}

/// Builds the transient run budget that carries goal and step context into the
/// executor's system prompt.
pub fn run_budget(goal: &GoalRow, step: &GoalStepRow) -> Value {
    let mut budget: Map<String, Value> = goal.budget.as_object().cloned().unwrap_or_default();
    budget.insert("mode".to_owned(), json!("goal"));
    budget.insert("goal_id".to_owned(), json!(goal.id));
    budget.insert("goal_step_id".to_owned(), json!(step.id));
    budget.insert("goal_title".to_owned(), json!(goal.title));
    budget.insert("goal_objective".to_owned(), json!(goal.objective));
    budget.insert(
        "goal_completion_criteria".to_owned(),
        json!(goal.completion_criteria),
    );
    budget.insert("goal_step_title".to_owned(), json!(step.title));
    budget.insert("goal_step_detail".to_owned(), json!(step.detail));
    budget.insert(
        "goal_step_completion_criteria".to_owned(),
        json!(step.completion_criteria),
    );
    Value::Object(budget)
}

/// Lists goals of a session, newest first.
pub async fn list_for_session(
    tx: &mut TenantTx<'_>,
    session_id: SessionId,
) -> Result<Vec<GoalRow>> {
    let tenant_id = tx.tenant_id();
    let rows = sqlx::query_as::<_, GoalRow>(
        "SELECT * FROM goals
          WHERE tenant_id = $1 AND session_id = $2
          ORDER BY updated_at DESC, id",
    )
    .bind(tenant_id.into_inner())
    .bind(session_id.into_inner())
    .fetch_all(tx.conn())
    .await?;
    Ok(rows)
}

/// Loads one goal.
pub async fn get(tx: &mut TenantTx<'_>, goal_id: Uuid) -> Result<GoalRow> {
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, GoalRow>("SELECT * FROM goals WHERE tenant_id = $1 AND id = $2")
        .bind(tenant_id.into_inner())
        .bind(goal_id)
        .fetch_optional(tx.conn())
        .await?;
    row.ok_or_else(|| StoreError::not_found("goal", goal_id))
}

/// Loads and locks one goal for a state transition.
async fn get_for_update(tx: &mut TenantTx<'_>, goal_id: Uuid) -> Result<GoalRow> {
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, GoalRow>(
        "SELECT * FROM goals
          WHERE tenant_id = $1 AND id = $2
          FOR UPDATE",
    )
    .bind(tenant_id.into_inner())
    .bind(goal_id)
    .fetch_optional(tx.conn())
    .await?;
    row.ok_or_else(|| StoreError::not_found("goal", goal_id))
}

/// Lists a goal's ordered steps.
pub async fn steps(tx: &mut TenantTx<'_>, goal_id: Uuid) -> Result<Vec<GoalStepRow>> {
    let tenant_id = tx.tenant_id();
    let rows = sqlx::query_as::<_, GoalStepRow>(
        "SELECT * FROM goal_steps
          WHERE tenant_id = $1 AND goal_id = $2
          ORDER BY position, id",
    )
    .bind(tenant_id.into_inner())
    .bind(goal_id)
    .fetch_all(tx.conn())
    .await?;
    Ok(rows)
}

/// Lists the append-only activity stream of a goal.
pub async fn events(tx: &mut TenantTx<'_>, goal_id: Uuid) -> Result<Vec<GoalEventRow>> {
    let tenant_id = tx.tenant_id();
    let rows = sqlx::query_as::<_, GoalEventRow>(
        "SELECT * FROM goal_events
          WHERE tenant_id = $1 AND goal_id = $2
          ORDER BY created_at, id",
    )
    .bind(tenant_id.into_inner())
    .bind(goal_id)
    .fetch_all(tx.conn())
    .await?;
    Ok(rows)
}

async fn insert_event(
    tx: &mut TenantTx<'_>,
    goal: &GoalRow,
    actor_user_id: Option<UserId>,
    kind: &str,
    payload: Value,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO goal_events
            (tenant_id, space_id, goal_id, actor_user_id, kind, payload)
         VALUES ($1, $2, $3, $4, $5, $6)",
    )
    .bind(goal.tenant_id.into_inner())
    .bind(goal.space_id.into_inner())
    .bind(goal.id)
    .bind(actor_user_id.map(UserId::into_inner))
    .bind(kind)
    .bind(payload)
    .execute(tx.conn())
    .await?;
    Ok(())
}

async fn notify_waiting(
    tx: &mut TenantTx<'_>,
    goal: &GoalRow,
    title: &str,
    body: &str,
) -> Result<()> {
    let Some(user_id) = goal.acting_user_id.or(goal.created_by_user_id) else {
        return Ok(());
    };
    let link = format!("session:{}", goal.session_id);
    notifications::create(
        tx,
        notifications::NewNotification {
            space_id: goal.space_id,
            user_id,
            kind: "goal",
            title,
            body,
            link: Some(&link),
        },
    )
    .await?;
    Ok(())
}

async fn replace_steps(
    tx: &mut TenantTx<'_>,
    goal: &GoalRow,
    input: &[GoalStepInput],
) -> Result<Vec<GoalStepRow>> {
    sqlx::query("DELETE FROM goal_steps WHERE tenant_id = $1 AND goal_id = $2")
        .bind(goal.tenant_id.into_inner())
        .bind(goal.id)
        .execute(tx.conn())
        .await?;
    for (position, step) in input.iter().enumerate() {
        sqlx::query(
            "INSERT INTO goal_steps
                (id, tenant_id, space_id, goal_id, position, title, detail,
                 completion_criteria, checkpoint)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
        )
        .bind(Uuid::new_v4())
        .bind(goal.tenant_id.into_inner())
        .bind(goal.space_id.into_inner())
        .bind(goal.id)
        .bind(i32::try_from(position).unwrap_or(i32::MAX))
        .bind(step.title.trim())
        .bind(step.detail.trim())
        .bind(step.completion_criteria.trim())
        .bind(step.checkpoint)
        .execute(tx.conn())
        .await?;
    }
    steps(tx, goal.id).await
}

/// Creates or replaces the proposed goal generated in a goal-mode run.
pub async fn propose_for_run(
    tx: &mut TenantTx<'_>,
    run_id: RunId,
    input: &GoalInput,
) -> Result<(GoalRow, Vec<GoalStepRow>)> {
    validate(input)?;
    let run = runs::get(tx, run_id).await?;
    let tenant_id = tx.tenant_id();
    let existing = sqlx::query_as::<_, GoalRow>(
        "SELECT * FROM goals
          WHERE tenant_id = $1
            AND session_id = $2
            AND status = 'proposed'
          ORDER BY updated_at DESC, id
          LIMIT 1
          FOR UPDATE",
    )
    .bind(tenant_id.into_inner())
    .bind(run.session_id.into_inner())
    .fetch_optional(tx.conn())
    .await?;
    let base_budget = strip_goal_context(&run.budget);
    let goal = if let Some(existing) = existing {
        sqlx::query_as::<_, GoalRow>(
            "UPDATE goals
                SET created_by_user_id = COALESCE($3, created_by_user_id),
                    acting_user_id = COALESCE($3, acting_user_id),
                    agent_id = $4,
                    title = $5,
                    objective = $6,
                    completion_criteria = $7,
                    model = $8,
                    budget = $9,
                    updated_at = now()
              WHERE tenant_id = $1 AND id = $2
              RETURNING *",
        )
        .bind(tenant_id.into_inner())
        .bind(existing.id)
        .bind(run.created_by_user_id.map(UserId::into_inner))
        .bind(run.agent_id.map(AgentId::into_inner))
        .bind(input.title.trim())
        .bind(input.objective.trim())
        .bind(input.completion_criteria.trim())
        .bind(&run.model)
        .bind(base_budget)
        .fetch_one(tx.conn())
        .await?
    } else {
        sqlx::query_as::<_, GoalRow>(
            "INSERT INTO goals
                (id, tenant_id, space_id, session_id, created_by_user_id,
                 acting_user_id, agent_id, title, objective,
                 completion_criteria, status, model, budget)
             VALUES ($1, $2, $3, $4, $5, $5, $6, $7, $8, $9,
                     'proposed', $10, $11)
             RETURNING *",
        )
        .bind(Uuid::new_v4())
        .bind(tenant_id.into_inner())
        .bind(run.space_id.into_inner())
        .bind(run.session_id.into_inner())
        .bind(run.created_by_user_id.map(UserId::into_inner))
        .bind(run.agent_id.map(AgentId::into_inner))
        .bind(input.title.trim())
        .bind(input.objective.trim())
        .bind(input.completion_criteria.trim())
        .bind(&run.model)
        .bind(base_budget)
        .fetch_one(tx.conn())
        .await?
    };
    let steps = replace_steps(tx, &goal, &input.steps).await?;
    insert_event(
        tx,
        &goal,
        run.created_by_user_id,
        "proposed",
        json!({"run_id": run_id}),
    )
    .await?;
    Ok((goal, steps))
}

fn strip_goal_context(value: &Value) -> Value {
    let mut budget = value.as_object().cloned().unwrap_or_default();
    for key in [
        "goal_id",
        "goal_step_id",
        "goal_title",
        "goal_objective",
        "goal_completion_criteria",
        "goal_step_title",
        "goal_step_detail",
        "goal_step_completion_criteria",
    ] {
        budget.remove(key);
    }
    Value::Object(budget)
}

async fn create_from_plan_row(
    tx: &mut TenantTx<'_>,
    plan: &PlanRow,
    actor_user_id: Option<UserId>,
) -> Result<GoalRow> {
    let plan_steps = plans::steps(tx, plan.id).await?;
    let steps: Vec<GoalStepInput> = plan_steps
        .into_iter()
        .map(|step| GoalStepInput {
            title: step.title,
            detail: step.detail,
            completion_criteria: step.completion_criteria,
            checkpoint: step.checkpoint,
        })
        .collect();
    if steps.is_empty() {
        return Err(StoreError::Conflict(
            "a plan must contain at least one step before it can become a goal".to_owned(),
        ));
    }
    let goal = sqlx::query_as::<_, GoalRow>(
        "INSERT INTO goals
            (id, tenant_id, space_id, session_id, source_plan_id,
             created_by_user_id, acting_user_id, title, objective,
             completion_criteria, status)
         VALUES ($1, $2, $3, $4, $5, $6, $6, $7, $8, $9, 'proposed')
         RETURNING *",
    )
    .bind(Uuid::new_v4())
    .bind(plan.tenant_id.into_inner())
    .bind(plan.space_id.into_inner())
    .bind(plan.session_id.into_inner())
    .bind(plan.id)
    .bind(
        actor_user_id
            .or(plan.created_by_user_id)
            .map(UserId::into_inner),
    )
    .bind(&plan.title)
    .bind(&plan.objective)
    .bind("所有步骤完成并满足各自的完成标准")
    .fetch_one(tx.conn())
    .await?;
    replace_steps(tx, &goal, &steps).await?;
    insert_event(
        tx,
        &goal,
        actor_user_id,
        "created_from_plan",
        json!({"plan_id": plan.id, "plan_version": plan.version}),
    )
    .await?;
    Ok(goal)
}

async fn current_step(tx: &mut TenantTx<'_>, goal_id: Uuid) -> Result<Option<GoalStepRow>> {
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, GoalStepRow>(
        "SELECT * FROM goal_steps
          WHERE tenant_id = $1 AND goal_id = $2
            AND status IN ('in_progress', 'blocked', 'pending')
          ORDER BY
            CASE status
              WHEN 'in_progress' THEN 0
              WHEN 'blocked' THEN 1
              ELSE 2
            END,
            position, id
          LIMIT 1
          FOR UPDATE",
    )
    .bind(tenant_id.into_inner())
    .bind(goal_id)
    .fetch_optional(tx.conn())
    .await?;
    Ok(row)
}

async fn activate_step(
    tx: &mut TenantTx<'_>,
    goal: &GoalRow,
    step: &GoalStepRow,
) -> Result<GoalStepRow> {
    let row = sqlx::query_as::<_, GoalStepRow>(
        "UPDATE goal_steps
            SET status = 'in_progress',
                started_at = COALESCE(started_at, now()),
                completed_at = NULL,
                updated_at = now()
          WHERE tenant_id = $1 AND id = $2 AND goal_id = $3
         RETURNING *",
    )
    .bind(goal.tenant_id.into_inner())
    .bind(step.id)
    .bind(goal.id)
    .fetch_one(tx.conn())
    .await?;
    Ok(row)
}

async fn active_run_exists(tx: &mut TenantTx<'_>, goal_id: Uuid) -> Result<bool> {
    let tenant_id = tx.tenant_id();
    let exists = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS (
            SELECT 1 FROM runs
             WHERE tenant_id = $1 AND goal_id = $2
               AND status IN ('queued', 'streaming', 'tool_call', 'waiting_approval')
        )",
    )
    .bind(tenant_id.into_inner())
    .bind(goal_id)
    .fetch_one(tx.conn())
    .await?;
    Ok(exists)
}

async fn acting_user_can_continue(tx: &mut TenantTx<'_>, goal: &GoalRow) -> Result<bool> {
    let Some(user_id) = goal.acting_user_id else {
        return Ok(false);
    };
    let allowed = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS (
            SELECT 1 FROM memberships
             WHERE tenant_id = $1
               AND space_id = $2
               AND user_id = $3
               AND role IN ('owner', 'admin', 'member')
        )",
    )
    .bind(goal.tenant_id.into_inner())
    .bind(goal.space_id.into_inner())
    .bind(user_id.into_inner())
    .fetch_one(tx.conn())
    .await?;
    Ok(allowed)
}

async fn queue_run(
    tx: &mut TenantTx<'_>,
    goal: &GoalRow,
    step: &GoalStepRow,
    parent_run_id: Option<RunId>,
) -> Result<RunRow> {
    if goal.model.trim().is_empty() {
        return Err(StoreError::Conflict(
            "goal has no executable model".to_owned(),
        ));
    }
    if active_run_exists(tx, goal.id).await? {
        return Err(StoreError::Conflict(
            "goal already has an active run".to_owned(),
        ));
    }
    let run = runs::create(
        tx,
        runs::NewRun {
            session_id: goal.session_id,
            parent_run_id,
            agent_id: goal.agent_id,
            created_by_user_id: goal.acting_user_id,
            model: &goal.model,
            budget: Some(run_budget(goal, step)),
        },
    )
    .await?;
    runs::bind_goal(tx, run.id, goal.id, step.id).await
}

async fn start_locked(
    tx: &mut TenantTx<'_>,
    goal: GoalRow,
    config: &GoalRunConfig,
) -> Result<PreparedGoalRun> {
    let budget = strip_goal_context(&config.budget);
    let goal = sqlx::query_as::<_, GoalRow>(
        "UPDATE goals
            SET status = 'active',
                pause_reason = NULL,
                model = $2,
                budget = $3,
                agent_id = COALESCE($4, agent_id),
                acting_user_id = COALESCE($5, acting_user_id),
                started_at = COALESCE(started_at, now()),
                finished_at = NULL,
                updated_at = now()
          WHERE tenant_id = $1 AND id = $6
          RETURNING *",
    )
    .bind(goal.tenant_id.into_inner())
    .bind(&config.model)
    .bind(budget)
    .bind(config.agent_id.map(AgentId::into_inner))
    .bind(config.actor_user_id.map(UserId::into_inner))
    .bind(goal.id)
    .fetch_one(tx.conn())
    .await?;
    let Some(step) = current_step(tx, goal.id).await? else {
        let waiting = sqlx::query_as::<_, GoalRow>(
            "UPDATE goals
                SET status = 'awaiting_completion', updated_at = now()
              WHERE tenant_id = $1 AND id = $2
              RETURNING *",
        )
        .bind(goal.tenant_id.into_inner())
        .bind(goal.id)
        .fetch_one(tx.conn())
        .await?;
        insert_event(
            tx,
            &waiting,
            config.actor_user_id,
            "awaiting_completion",
            json!({}),
        )
        .await?;
        return Err(StoreError::Conflict(
            "goal has no remaining steps; confirm completion".to_owned(),
        ));
    };
    let step = activate_step(tx, &goal, &step).await?;
    insert_event(
        tx,
        &goal,
        config.actor_user_id,
        "started",
        json!({"step_id": step.id, "step_title": step.title}),
    )
    .await?;
    let run = queue_run(tx, &goal, &step, None).await?;
    insert_event(
        tx,
        &goal,
        config.actor_user_id,
        "run_queued",
        json!({"run_id": run.id, "step_id": step.id}),
    )
    .await?;
    Ok(PreparedGoalRun { goal, step })
}

/// Confirms a plan snapshot, copies its steps into a goal, and queues step 1.
pub async fn confirm_plan_and_start(
    tx: &mut TenantTx<'_>,
    plan_id: Uuid,
    config: &GoalRunConfig,
) -> Result<(PlanRow, PreparedGoalRun)> {
    let plan = plans::confirm(tx, plan_id).await?;
    let goal = create_from_plan_row(tx, &plan, config.actor_user_id).await?;
    let prepared = start_locked(tx, goal, config).await?;
    Ok((plan, prepared))
}

/// Confirms a directly proposed goal and queues step 1.
pub async fn start(
    tx: &mut TenantTx<'_>,
    goal_id: Uuid,
    config: &GoalRunConfig,
) -> Result<PreparedGoalRun> {
    let goal = get_for_update(tx, goal_id).await?;
    if goal.status != "proposed" {
        return Err(StoreError::Conflict(
            "only a proposed goal can be started".to_owned(),
        ));
    }
    start_locked(tx, goal, config).await
}

/// Resumes a paused or waiting goal after the user resolves its blocker.
pub async fn resume(
    tx: &mut TenantTx<'_>,
    goal_id: Uuid,
    config: &GoalRunConfig,
) -> Result<PreparedGoalRun> {
    let goal = get_for_update(tx, goal_id).await?;
    if !matches!(goal.status.as_str(), "paused" | "waiting_user") {
        return Err(StoreError::Conflict(
            "only a paused or waiting goal can be resumed".to_owned(),
        ));
    }
    start_locked(tx, goal, config).await
}

/// Selects and activates the current step when a user starts a run against an
/// existing goal through the ordinary run endpoint.
pub async fn prepare_existing_run(
    tx: &mut TenantTx<'_>,
    goal_id: Uuid,
    session_id: SessionId,
    config: &GoalRunConfig,
) -> Result<PreparedGoalRun> {
    let goal = get_for_update(tx, goal_id).await?;
    if goal.session_id != session_id {
        return Err(StoreError::not_found("goal", goal_id));
    }
    if matches!(
        goal.status.as_str(),
        "proposed" | "awaiting_completion" | "completed" | "cancelled"
    ) {
        return Err(StoreError::Conflict(format!(
            "goal is {} and cannot accept another run",
            goal.status
        )));
    }
    let budget = strip_goal_context(&config.budget);
    let goal = sqlx::query_as::<_, GoalRow>(
        "UPDATE goals
            SET status = 'active',
                pause_reason = NULL,
                model = CASE WHEN $2 <> '' THEN $2 ELSE model END,
                budget = CASE WHEN $3 = '{}'::jsonb THEN budget ELSE $3 END,
                agent_id = COALESCE($4, agent_id),
                acting_user_id = COALESCE($5, acting_user_id),
                updated_at = now()
          WHERE tenant_id = $1 AND id = $6
          RETURNING *",
    )
    .bind(goal.tenant_id.into_inner())
    .bind(&config.model)
    .bind(budget)
    .bind(config.agent_id.map(AgentId::into_inner))
    .bind(config.actor_user_id.map(UserId::into_inner))
    .bind(goal.id)
    .fetch_one(tx.conn())
    .await?;
    let Some(step) = current_step(tx, goal.id).await? else {
        return Err(StoreError::Conflict(
            "goal has no remaining step; confirm completion".to_owned(),
        ));
    };
    let step = activate_step(tx, &goal, &step).await?;
    Ok(PreparedGoalRun { goal, step })
}

/// Pauses a goal without discarding its progress.
pub async fn pause(
    tx: &mut TenantTx<'_>,
    goal_id: Uuid,
    actor_user_id: Option<UserId>,
) -> Result<GoalRow> {
    let goal = get_for_update(tx, goal_id).await?;
    if !matches!(goal.status.as_str(), "active" | "waiting_user") {
        return Err(StoreError::Conflict("goal cannot be paused".to_owned()));
    }
    let row = sqlx::query_as::<_, GoalRow>(
        "UPDATE goals
            SET status = 'paused', pause_reason = 'user_paused', updated_at = now()
          WHERE tenant_id = $1 AND id = $2
          RETURNING *",
    )
    .bind(goal.tenant_id.into_inner())
    .bind(goal.id)
    .fetch_one(tx.conn())
    .await?;
    insert_event(tx, &row, actor_user_id, "paused", json!({})).await?;
    Ok(row)
}

/// Pauses automatic continuation when ordinary conversation activity starts in
/// the same session, so unrelated turns are never folded into goal execution.
pub async fn pause_for_other_activity(
    tx: &mut TenantTx<'_>,
    session_id: SessionId,
    actor_user_id: Option<UserId>,
) -> Result<()> {
    let tenant_id = tx.tenant_id();
    let rows = sqlx::query_as::<_, GoalRow>(
        "UPDATE goals
            SET status = 'paused', pause_reason = 'other_activity', updated_at = now()
          WHERE tenant_id = $1 AND session_id = $2 AND status = 'active'
          RETURNING *",
    )
    .bind(tenant_id.into_inner())
    .bind(session_id.into_inner())
    .fetch_all(tx.conn())
    .await?;
    for goal in rows {
        insert_event(
            tx,
            &goal,
            actor_user_id,
            "paused",
            json!({"reason": "other_activity"}),
        )
        .await?;
    }
    Ok(())
}

/// Cancels a goal and prevents any further continuation.
pub async fn cancel(
    tx: &mut TenantTx<'_>,
    goal_id: Uuid,
    actor_user_id: Option<UserId>,
) -> Result<GoalRow> {
    let goal = get_for_update(tx, goal_id).await?;
    if matches!(goal.status.as_str(), "completed" | "cancelled") {
        return Ok(goal);
    }
    let row = sqlx::query_as::<_, GoalRow>(
        "UPDATE goals
            SET status = 'cancelled', pause_reason = 'user_cancelled',
                finished_at = now(), updated_at = now()
          WHERE tenant_id = $1 AND id = $2
          RETURNING *",
    )
    .bind(goal.tenant_id.into_inner())
    .bind(goal.id)
    .fetch_one(tx.conn())
    .await?;
    insert_event(tx, &row, actor_user_id, "cancelled", json!({})).await?;
    Ok(row)
}

/// Marks a goal complete. Unfinished steps are preserved as skipped.
pub async fn complete(
    tx: &mut TenantTx<'_>,
    goal_id: Uuid,
    actor_user_id: Option<UserId>,
) -> Result<GoalRow> {
    let goal = get_for_update(tx, goal_id).await?;
    if matches!(goal.status.as_str(), "completed" | "cancelled" | "proposed") {
        return Err(StoreError::Conflict(
            "goal cannot be marked complete".to_owned(),
        ));
    }
    sqlx::query(
        "UPDATE goal_steps
            SET status = 'skipped', updated_at = now()
          WHERE tenant_id = $1 AND goal_id = $2
            AND status IN ('pending', 'in_progress', 'blocked')",
    )
    .bind(goal.tenant_id.into_inner())
    .bind(goal.id)
    .execute(tx.conn())
    .await?;
    let row = sqlx::query_as::<_, GoalRow>(
        "UPDATE goals
            SET status = 'completed', pause_reason = NULL,
                finished_at = now(), updated_at = now()
          WHERE tenant_id = $1 AND id = $2
          RETURNING *",
    )
    .bind(goal.tenant_id.into_inner())
    .bind(goal.id)
    .fetch_one(tx.conn())
    .await?;
    insert_event(tx, &row, actor_user_id, "completed", json!({})).await?;
    Ok(row)
}

/// Updates editable goal content before start or while execution is paused.
pub async fn update_editable(
    tx: &mut TenantTx<'_>,
    goal_id: Uuid,
    input: &GoalInput,
) -> Result<(GoalRow, Vec<GoalStepRow>)> {
    validate(input)?;
    let goal = get_for_update(tx, goal_id).await?;
    if !matches!(goal.status.as_str(), "proposed" | "paused" | "waiting_user") {
        return Err(StoreError::Conflict(
            "goal steps can only be edited before start or while paused/waiting".to_owned(),
        ));
    }
    let row = sqlx::query_as::<_, GoalRow>(
        "UPDATE goals
            SET title = $2, objective = $3, completion_criteria = $4,
                updated_at = now()
          WHERE tenant_id = $1 AND id = $5
          RETURNING *",
    )
    .bind(goal.tenant_id.into_inner())
    .bind(input.title.trim())
    .bind(input.objective.trim())
    .bind(input.completion_criteria.trim())
    .bind(goal.id)
    .fetch_one(tx.conn())
    .await?;
    let steps = if row.status == "proposed" {
        replace_steps(tx, &row, &input.steps).await?
    } else {
        let existing = steps(tx, row.id).await?;
        if input.steps.len() < existing.len() {
            return Err(StoreError::Conflict(
                "started goals cannot remove recorded steps; keep completed history".to_owned(),
            ));
        }
        for (position, step) in input.steps.iter().enumerate() {
            let position = i32::try_from(position).unwrap_or(i32::MAX);
            if existing.iter().any(|current| current.position == position) {
                sqlx::query(
                    "UPDATE goal_steps
                        SET title = $3, detail = $4, completion_criteria = $5,
                            checkpoint = $6, updated_at = now()
                      WHERE tenant_id = $1 AND goal_id = $2 AND position = $7
                        AND status IN ('pending', 'blocked')",
                )
                .bind(row.tenant_id.into_inner())
                .bind(row.id)
                .bind(step.title.trim())
                .bind(step.detail.trim())
                .bind(step.completion_criteria.trim())
                .bind(step.checkpoint)
                .bind(position)
                .execute(tx.conn())
                .await?;
            } else {
                sqlx::query(
                    "INSERT INTO goal_steps
                        (id, tenant_id, space_id, goal_id, position, title, detail,
                         completion_criteria, checkpoint)
                     VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
                )
                .bind(Uuid::new_v4())
                .bind(row.tenant_id.into_inner())
                .bind(row.space_id.into_inner())
                .bind(row.id)
                .bind(position)
                .bind(step.title.trim())
                .bind(step.detail.trim())
                .bind(step.completion_criteria.trim())
                .bind(step.checkpoint)
                .execute(tx.conn())
                .await?;
            }
        }
        steps(tx, row.id).await?
    };
    Ok((row, steps))
}

/// Records structured progress reported by the model.
pub async fn apply_progress(
    tx: &mut TenantTx<'_>,
    run_id: RunId,
    step_id: Option<Uuid>,
    status: &str,
    summary: &str,
    evidence: &[String],
) -> Result<(GoalRow, GoalStepRow)> {
    let run = runs::get(tx, run_id).await?;
    let goal_id = run
        .goal_id
        .ok_or_else(|| StoreError::Conflict("run is not bound to a goal".to_owned()))?;
    let goal = get_for_update(tx, goal_id).await?;
    if goal.status != "active" {
        return Err(StoreError::Conflict(format!(
            "goal is {} and cannot report progress",
            goal.status
        )));
    }
    let expected = run
        .goal_step_id
        .ok_or_else(|| StoreError::Conflict("run has no goal step".to_owned()))?;
    if step_id.is_some_and(|step_id| step_id != expected) {
        return Err(StoreError::Conflict(
            "progress must be reported for the current goal step".to_owned(),
        ));
    }
    if !matches!(status, "completed" | "blocked") {
        return Err(StoreError::Conflict(
            "progress status must be completed or blocked".to_owned(),
        ));
    }
    let step = sqlx::query_as::<_, GoalStepRow>(
        "SELECT * FROM goal_steps
          WHERE tenant_id = $1 AND id = $2 AND goal_id = $3
          FOR UPDATE",
    )
    .bind(goal.tenant_id.into_inner())
    .bind(expected)
    .bind(goal.id)
    .fetch_optional(tx.conn())
    .await?
    .ok_or_else(|| StoreError::not_found("goal step", expected))?;
    let mut entries = step.evidence.as_array().cloned().unwrap_or_default();
    entries.push(json!({
        "summary": summary.trim(),
        "details": evidence,
        "run_id": run_id,
        "recorded_at": Utc::now(),
    }));
    let evidence_json = Value::Array(entries);
    let step = if status == "completed" {
        sqlx::query_as::<_, GoalStepRow>(
            "UPDATE goal_steps
                SET status = 'completed', evidence = $3,
                    completed_at = now(), updated_at = now()
              WHERE tenant_id = $1 AND id = $2
              RETURNING *",
        )
        .bind(goal.tenant_id.into_inner())
        .bind(step.id)
        .bind(&evidence_json)
        .fetch_one(tx.conn())
        .await?
    } else {
        sqlx::query_as::<_, GoalStepRow>(
            "UPDATE goal_steps
                SET status = 'blocked', evidence = $3, updated_at = now()
              WHERE tenant_id = $1 AND id = $2
              RETURNING *",
        )
        .bind(goal.tenant_id.into_inner())
        .bind(step.id)
        .bind(&evidence_json)
        .fetch_one(tx.conn())
        .await?
    };
    let goal = if status == "blocked" {
        sqlx::query_as::<_, GoalRow>(
            "UPDATE goals
                SET status = 'waiting_user', pause_reason = 'step_blocked',
                    updated_at = now()
              WHERE tenant_id = $1 AND id = $2
              RETURNING *",
        )
        .bind(goal.tenant_id.into_inner())
        .bind(goal.id)
        .fetch_one(tx.conn())
        .await?
    } else if step.checkpoint {
        sqlx::query_as::<_, GoalRow>(
            "UPDATE goals
                SET status = 'waiting_user', pause_reason = 'checkpoint',
                    updated_at = now()
              WHERE tenant_id = $1 AND id = $2
              RETURNING *",
        )
        .bind(goal.tenant_id.into_inner())
        .bind(goal.id)
        .fetch_one(tx.conn())
        .await?
    } else {
        goal
    };
    if status == "blocked" {
        notify_waiting(
            tx,
            &goal,
            "目标步骤需要处理",
            &format!("{}：{}", goal.title, summary.trim()),
        )
        .await?;
    } else if step.checkpoint {
        notify_waiting(
            tx,
            &goal,
            "目标已到检查点",
            &format!("{}：{} 已完成", goal.title, step.title),
        )
        .await?;
    }
    insert_event(
        tx,
        &goal,
        run.created_by_user_id,
        if status == "completed" {
            "step_completed"
        } else {
            "step_blocked"
        },
        json!({
            "step_id": step.id,
            "step_title": step.title,
            "summary": summary,
            "evidence": evidence,
        }),
    )
    .await?;
    Ok((goal, step))
}

fn is_terminal_goal_step(status: &str) -> bool {
    matches!(status, "completed" | "skipped")
}

/// Called by the worker after a goal-bound run reaches a terminal state.
///
/// The current run is already terminal, so the next run can be queued without
/// violating the one-active-run constraint. Duplicate calls converge because
/// an existing active run prevents another enqueue.
pub async fn finish_run(
    tx: &mut TenantTx<'_>,
    run_id: RunId,
    status: RunStatus,
) -> Result<Option<GoalRow>> {
    let run = runs::get(tx, run_id).await?;
    let Some(goal_id) = run.goal_id else {
        return Ok(None);
    };
    let goal = get_for_update(tx, goal_id).await?;
    if goal.status != "active" {
        return Ok(Some(goal));
    }
    if !matches!(status, RunStatus::Completed) {
        let reason = if status == RunStatus::Cancelled {
            "run_cancelled"
        } else {
            "run_failed"
        };
        let waiting = sqlx::query_as::<_, GoalRow>(
            "UPDATE goals
                SET status = 'waiting_user', pause_reason = $2, updated_at = now()
              WHERE tenant_id = $1 AND id = $3
              RETURNING *",
        )
        .bind(goal.tenant_id.into_inner())
        .bind(reason)
        .bind(goal.id)
        .fetch_one(tx.conn())
        .await?;
        insert_event(
            tx,
            &waiting,
            run.created_by_user_id,
            reason,
            json!({"run_id": run_id}),
        )
        .await?;
        notify_waiting(
            tx,
            &waiting,
            "目标运行已停止",
            &format!("{} 需要你处理后才能继续", waiting.title),
        )
        .await?;
        return Ok(Some(waiting));
    }

    let all_steps = steps(tx, goal.id).await?;
    if all_steps
        .iter()
        .all(|step| is_terminal_goal_step(&step.status))
    {
        let waiting = sqlx::query_as::<_, GoalRow>(
            "UPDATE goals
                SET status = 'awaiting_completion', pause_reason = 'all_steps_completed',
                    updated_at = now()
              WHERE tenant_id = $1 AND id = $2
              RETURNING *",
        )
        .bind(goal.tenant_id.into_inner())
        .bind(goal.id)
        .fetch_one(tx.conn())
        .await?;
        insert_event(
            tx,
            &waiting,
            run.created_by_user_id,
            "awaiting_completion",
            json!({}),
        )
        .await?;
        notify_waiting(
            tx,
            &waiting,
            "目标等待完成确认",
            &format!("{} 的全部步骤已完成", waiting.title),
        )
        .await?;
        return Ok(Some(waiting));
    }

    let current = all_steps
        .iter()
        .find(|step| step.id == run.goal_step_id.unwrap_or(Uuid::nil()));
    let Some(current) = current else {
        return Ok(Some(goal));
    };
    if current.status == "blocked" || current.status != "completed" {
        let reason = if current.status == "blocked" {
            "step_blocked"
        } else {
            "step_outcome_unreported"
        };
        let waiting = sqlx::query_as::<_, GoalRow>(
            "UPDATE goals
                SET status = 'waiting_user', pause_reason = $2, updated_at = now()
              WHERE tenant_id = $1 AND id = $3
              RETURNING *",
        )
        .bind(goal.tenant_id.into_inner())
        .bind(reason)
        .bind(goal.id)
        .fetch_one(tx.conn())
        .await?;
        insert_event(
            tx,
            &waiting,
            run.created_by_user_id,
            reason,
            json!({"run_id": run_id, "step_id": current.id}),
        )
        .await?;
        notify_waiting(
            tx,
            &waiting,
            "目标步骤需要处理",
            &format!("{} 的当前步骤没有完成", waiting.title),
        )
        .await?;
        return Ok(Some(waiting));
    }
    if current.checkpoint {
        let waiting = sqlx::query_as::<_, GoalRow>(
            "UPDATE goals
                SET status = 'waiting_user', pause_reason = 'checkpoint',
                    updated_at = now()
              WHERE tenant_id = $1 AND id = $2
              RETURNING *",
        )
        .bind(goal.tenant_id.into_inner())
        .bind(goal.id)
        .fetch_one(tx.conn())
        .await?;
        notify_waiting(
            tx,
            &waiting,
            "目标已到检查点",
            &format!("{} 正在等待你确认下一步", waiting.title),
        )
        .await?;
        return Ok(Some(waiting));
    }
    let Some(next) = all_steps.iter().find(|step| step.status == "pending") else {
        return Ok(Some(goal));
    };
    if !acting_user_can_continue(tx, &goal).await? {
        let waiting = sqlx::query_as::<_, GoalRow>(
            "UPDATE goals
                SET status = 'waiting_user', pause_reason = 'actor_access_revoked',
                    updated_at = now()
              WHERE tenant_id = $1 AND id = $2
              RETURNING *",
        )
        .bind(goal.tenant_id.into_inner())
        .bind(goal.id)
        .fetch_one(tx.conn())
        .await?;
        insert_event(
            tx,
            &waiting,
            run.created_by_user_id,
            "actor_access_revoked",
            json!({"run_id": run_id}),
        )
        .await?;
        notify_waiting(
            tx,
            &waiting,
            "目标已暂停",
            &format!("{} 的执行者已失去空间访问权限", waiting.title),
        )
        .await?;
        return Ok(Some(waiting));
    }
    if active_run_exists(tx, goal.id).await? {
        return Ok(Some(goal));
    }
    let next = activate_step(tx, &goal, next).await?;
    let next_run = queue_run(tx, &goal, &next, Some(run_id)).await?;
    insert_event(
        tx,
        &goal,
        goal.acting_user_id,
        "run_queued",
        json!({"run_id": next_run.id, "step_id": next.id, "automatic": true}),
    )
    .await?;
    Ok(Some(goal))
}

/// Updates the stored acting user when a collaborator explicitly resumes.
pub async fn touch_actor(
    tx: &mut TenantTx<'_>,
    goal_id: Uuid,
    actor_user_id: UserId,
) -> Result<()> {
    sqlx::query(
        "UPDATE goals SET acting_user_id = $3, updated_at = now()
          WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tx.tenant_id().into_inner())
    .bind(goal_id)
    .bind(actor_user_id.into_inner())
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// Returns the active or waiting run associated with a goal.
pub async fn active_run_id(tx: &mut TenantTx<'_>, goal_id: Uuid) -> Result<Option<RunId>> {
    let tenant_id = tx.tenant_id();
    let id = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM runs
          WHERE tenant_id = $1 AND goal_id = $2
            AND status IN ('queued', 'streaming', 'tool_call', 'waiting_approval')
          ORDER BY created_at DESC LIMIT 1",
    )
    .bind(tenant_id.into_inner())
    .bind(goal_id)
    .fetch_optional(tx.conn())
    .await?;
    Ok(id.map(RunId::new))
}

/// Returns whether a goal belongs to the requested session.
pub fn goal_session(goal: &GoalRow) -> SessionId {
    goal.session_id
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use lanting_types::{SpaceId, TenantId};

    #[test]
    fn run_budget_carries_goal_and_step_context_without_losing_preferences() {
        let now = Utc.timestamp_opt(1_700_000_000, 0).unwrap();
        let goal = GoalRow {
            id: Uuid::from_u128(0x10),
            tenant_id: TenantId::new(Uuid::from_u128(0x01)),
            space_id: SpaceId::new(Uuid::from_u128(0x02)),
            session_id: SessionId::new(Uuid::from_u128(0x03)),
            source_plan_id: None,
            created_by_user_id: None,
            acting_user_id: None,
            agent_id: None,
            title: "Launch help center".to_owned(),
            objective: "Ship safely".to_owned(),
            completion_criteria: "All links verified".to_owned(),
            status: "active".to_owned(),
            pause_reason: None,
            model: "provider:model".to_owned(),
            budget: json!({"permission_mode": "approve_for_me"}),
            started_at: Some(now),
            finished_at: None,
            created_at: now,
            updated_at: now,
        };
        let step = GoalStepRow {
            id: Uuid::from_u128(0x11),
            tenant_id: goal.tenant_id,
            space_id: goal.space_id,
            goal_id: goal.id,
            position: 0,
            title: "Configure preview".to_owned(),
            detail: "Use the existing pipeline".to_owned(),
            completion_criteria: "Preview URL works".to_owned(),
            checkpoint: false,
            status: "in_progress".to_owned(),
            evidence: json!([]),
            started_at: Some(now),
            completed_at: None,
            created_at: now,
            updated_at: now,
        };

        let budget = run_budget(&goal, &step);
        assert_eq!(budget["mode"], json!("goal"));
        assert_eq!(budget["goal_id"], json!(goal.id));
        assert_eq!(budget["goal_step_id"], json!(step.id));
        assert_eq!(budget["goal_step_title"], json!("Configure preview"));
        assert_eq!(budget["permission_mode"], json!("approve_for_me"));
    }
}
