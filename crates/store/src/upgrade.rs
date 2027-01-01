//! Persistence for platform administration and local execution.

use chrono::{DateTime, Utc};
use lanting_authz::Role;
use lanting_execution::{
    ExecutionTarget, LocalExecutorJob, LocalExecutorResult, LocalOperation, PermissionMode,
};
use lanting_types::{SpaceId, TenantId, UserId};
use serde::Serialize;
use serde_json::Value;
use sqlx::FromRow;
use uuid::Uuid;

use crate::error::{Result, StoreError};
use crate::{Store, memberships, spaces};

/// A deployment-level administrator.
#[derive(Clone, Debug, Serialize, FromRow)]
pub struct PlatformAdminRow {
    pub user_id: Uuid,
    pub email: String,
    pub display_name: String,
    pub created_at: DateTime<Utc>,
}

/// A space visible to a platform administrator.
#[derive(Clone, Debug, Serialize, FromRow)]
pub struct PlatformSpaceRow {
    pub tenant_id: Uuid,
    pub tenant_name: String,
    pub space_id: Uuid,
    pub space_name: String,
    pub admin_count: i64,
    pub member_count: i64,
    pub created_at: DateTime<Utc>,
}

/// A paired desktop executor. Token hashes are never returned here.
#[derive(Clone, Debug, Serialize, FromRow)]
pub struct DeviceRow {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub user_id: Uuid,
    pub name: String,
    pub platform: String,
    pub executor_version: String,
    pub capabilities: Value,
    pub status: String,
    pub last_seen_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub revoked_at: Option<DateTime<Utc>>,
}

/// Device identity resolved from a bearer token.
#[derive(Clone, Debug, FromRow)]
pub struct DeviceAuth {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub user_id: Uuid,
    pub status: String,
}

/// A leased local operation.
#[derive(Clone, Debug, FromRow)]
pub struct JobRow {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub space_id: Uuid,
    pub device_id: Uuid,
    pub user_id: Uuid,
    pub run_id: Option<Uuid>,
    pub permission_mode: String,
    pub execution_target: String,
    pub operation: Value,
    pub status: String,
}

impl TryFrom<JobRow> for LocalExecutorJob {
    type Error = StoreError;

    fn try_from(row: JobRow) -> Result<Self> {
        let permission_mode = PermissionMode::parse(&row.permission_mode).ok_or_else(|| {
            StoreError::Conflict(format!(
                "unknown local executor permission mode {}",
                row.permission_mode
            ))
        })?;
        let execution_target = match row.execution_target.as_str() {
            "local_sandbox" => ExecutionTarget::LocalSandbox,
            "local_host" => ExecutionTarget::LocalHost,
            value => {
                return Err(StoreError::Conflict(format!(
                    "unknown local executor target {value}"
                )));
            }
        };
        let workspace_grant_id = operation_grant_id(&row.operation)?;
        let operation = serde_json::from_value::<LocalOperation>(row.operation)?;
        Ok(Self {
            id: row.id,
            workspace_grant_id,
            permission_mode,
            execution_target,
            operation,
        })
    }
}

fn operation_grant_id(operation: &Value) -> Result<Uuid> {
    operation
        .get("workspace_grant_id")
        .and_then(Value::as_str)
        .and_then(|value| value.parse().ok())
        .ok_or_else(|| StoreError::Conflict("local operation has no workspace grant".to_owned()))
}

impl Store {
    /// Returns whether a user is a deployment-level administrator.
    pub async fn is_platform_admin(&self, user_id: UserId) -> Result<bool> {
        let exists: bool = sqlx::query_scalar(
            "SELECT EXISTS(
                 SELECT 1 FROM platform_admins WHERE user_id = $1
                 UNION ALL
                 SELECT 1
                   FROM users u
                   JOIN platform_admin_emails e ON e.email = lower(u.email)
                  WHERE u.id = $1
             )",
        )
        .bind(user_id.into_inner())
        .fetch_one(&self.pool)
        .await?;
        Ok(exists)
    }

    /// Grants platform administration to an email before its first sign-in.
    pub async fn bootstrap_platform_admin_email(&self, email: &str) -> Result<()> {
        let email = email.trim().to_ascii_lowercase();
        if !email.contains('@') {
            return Err(StoreError::Conflict(
                "platform administrator email is invalid".to_owned(),
            ));
        }
        sqlx::query(
            "INSERT INTO platform_admin_emails (email)
             VALUES ($1) ON CONFLICT (email) DO NOTHING",
        )
        .bind(email)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Bootstraps the first platform administrator. It is intentionally
    /// one-shot: later grants go through an existing administrator.
    pub async fn bootstrap_platform_admin(&self, user_id: UserId) -> Result<bool> {
        let mut tx = self.pool.begin().await?;
        let exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM platform_admins)")
            .fetch_one(&mut *tx)
            .await?;
        if exists {
            tx.rollback().await?;
            return Ok(false);
        }
        sqlx::query("INSERT INTO platform_admins (user_id) VALUES ($1)")
            .bind(user_id.into_inner())
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(true)
    }

    /// Lists platform administrators.
    pub async fn list_platform_admins(&self) -> Result<Vec<PlatformAdminRow>> {
        Ok(sqlx::query_as::<_, PlatformAdminRow>(
            "SELECT a.user_id, u.email, u.display_name, a.created_at
               FROM platform_admins a
               JOIN users u ON u.id = a.user_id
              ORDER BY a.created_at, a.user_id",
        )
        .fetch_all(&self.pool)
        .await?)
    }

    /// Grants platform administration while keeping an existing bootstrap
    /// administrator as the audit actor.
    pub async fn grant_platform_admin(
        &self,
        actor: UserId,
        user_id: UserId,
    ) -> Result<PlatformAdminRow> {
        if !self.is_platform_admin(actor).await? {
            return Err(StoreError::Conflict(
                "platform administrator permission required".to_owned(),
            ));
        }
        sqlx::query(
            "INSERT INTO platform_admins (user_id, granted_by)
             VALUES ($1, $2) ON CONFLICT (user_id) DO NOTHING",
        )
        .bind(user_id.into_inner())
        .bind(actor.into_inner())
        .execute(&self.pool)
        .await?;
        self.audit_platform(
            actor,
            None,
            None,
            "platform_admin.grant",
            &user_id.to_string(),
        )
        .await?;
        self.list_platform_admins()
            .await?
            .into_iter()
            .find(|row| row.user_id == user_id.into_inner())
            .ok_or_else(|| StoreError::not_found("user", user_id))
    }

    /// Revokes platform administration but refuses to remove the last one.
    pub async fn revoke_platform_admin(&self, actor: UserId, user_id: UserId) -> Result<()> {
        if !self.is_platform_admin(actor).await? {
            return Err(StoreError::Conflict(
                "platform administrator permission required".to_owned(),
            ));
        }
        let mut tx = self.pool.begin().await?;
        let count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM platform_admins WHERE user_id <> $1 FOR UPDATE",
        )
        .bind(user_id.into_inner())
        .fetch_one(&mut *tx)
        .await?;
        if count == 0 {
            return Err(StoreError::Conflict(
                "the last platform administrator cannot be removed".to_owned(),
            ));
        }
        sqlx::query("DELETE FROM platform_admins WHERE user_id = $1")
            .bind(user_id.into_inner())
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        self.audit_platform(
            actor,
            None,
            None,
            "platform_admin.revoke",
            &user_id.to_string(),
        )
        .await?;
        Ok(())
    }

    /// Lists every space and its membership counts for platform management.
    pub async fn list_platform_spaces(&self) -> Result<Vec<PlatformSpaceRow>> {
        let mut tx = self.pool.begin().await?;
        sqlx::query("SELECT set_config('app.platform_admin_directory', 'on', true)")
            .execute(&mut *tx)
            .await?;
        // Existing tenant policies cast app.tenant_id before OR-combining
        // policies, so a valid placeholder prevents an empty-string cast.
        // The platform directory policy remains the only one that admits rows.
        sqlx::query(
            "SELECT set_config('app.tenant_id', '00000000-0000-0000-0000-000000000000', true)",
        )
        .execute(&mut *tx)
        .await?;
        let rows = sqlx::query_as::<_, PlatformSpaceRow>(
            "SELECT s.tenant_id, t.name AS tenant_name, s.id AS space_id,
                    s.name AS space_name,
                    count(m.user_id) FILTER (WHERE m.role = 'admin') AS admin_count,
                    count(m.user_id) AS member_count,
                    s.created_at
               FROM spaces s
               JOIN tenants t ON t.id = s.tenant_id
               LEFT JOIN memberships m
                 ON m.tenant_id = s.tenant_id AND m.space_id = s.id
              GROUP BY s.tenant_id, t.name, s.id
              ORDER BY t.name, s.name, s.id",
        )
        .fetch_all(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(rows)
    }

    /// Creates a space and its first administrator on behalf of a platform
    /// administrator. The administrator is not made a space member.
    pub async fn create_platform_space(
        &self,
        actor: UserId,
        tenant_id: TenantId,
        name: &str,
        administrator: UserId,
    ) -> Result<PlatformSpaceRow> {
        if !self.is_platform_admin(actor).await? {
            return Err(StoreError::Conflict(
                "platform administrator permission required".to_owned(),
            ));
        }
        let mut tx = self.begin_tenant(tenant_id).await?;
        let space = spaces::create(&mut tx, name).await?;
        memberships::upsert(&mut tx, space.id, administrator, Role::Admin).await?;
        tx.commit().await?;
        self.audit_platform(
            actor,
            Some(tenant_id),
            Some(space.id),
            "space.create",
            &space.id.to_string(),
        )
        .await?;
        self.list_platform_spaces()
            .await?
            .into_iter()
            .find(|row| row.space_id == space.id.into_inner())
            .ok_or_else(|| StoreError::not_found("space", space.id))
    }

    /// Lists members for platform administration without making the platform
    /// administrator a member of the space.
    pub async fn list_platform_members(
        &self,
        actor: UserId,
        tenant_id: TenantId,
        space_id: SpaceId,
    ) -> Result<Vec<crate::models::MembershipRow>> {
        if !self.is_platform_admin(actor).await? {
            return Err(StoreError::Conflict(
                "platform administrator permission required".to_owned(),
            ));
        }
        let mut tx = self.begin_tenant(tenant_id).await?;
        let rows = memberships::list(&mut tx, space_id).await?;
        tx.commit().await?;
        Ok(rows)
    }

    /// Adds or changes a member through platform administration.
    pub async fn set_platform_member_role(
        &self,
        actor: UserId,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        role: Role,
    ) -> Result<crate::models::MembershipRow> {
        if !self.is_platform_admin(actor).await? {
            return Err(StoreError::Conflict(
                "platform administrator permission required".to_owned(),
            ));
        }
        if role == Role::Owner {
            return Err(StoreError::Conflict(
                "space roles are admin, member and viewer".to_owned(),
            ));
        }
        let mut tx = self.begin_tenant(tenant_id).await?;
        let members = memberships::list(&mut tx, space_id).await?;
        let target = members.iter().find(|member| member.user_id == user_id);
        if target.is_some_and(|member| matches!(member.role, Role::Admin | Role::Owner))
            && role != Role::Admin
            && members
                .iter()
                .filter(|member| matches!(member.role, Role::Admin | Role::Owner))
                .count()
                <= 1
        {
            return Err(StoreError::Conflict(
                "the last space administrator cannot be demoted".to_owned(),
            ));
        }
        memberships::upsert(&mut tx, space_id, user_id, role).await?;
        let row = memberships::get(&mut tx, space_id, user_id)
            .await?
            .ok_or_else(|| StoreError::not_found("membership", user_id))?;
        tx.commit().await?;
        self.audit_platform(
            actor,
            Some(tenant_id),
            Some(space_id),
            "member.update_role",
            &user_id.to_string(),
        )
        .await?;
        Ok(row)
    }

    /// Removes a member while protecting the final administrator.
    pub async fn remove_platform_member(
        &self,
        actor: UserId,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
    ) -> Result<()> {
        if !self.is_platform_admin(actor).await? {
            return Err(StoreError::Conflict(
                "platform administrator permission required".to_owned(),
            ));
        }
        let mut tx = self.begin_tenant(tenant_id).await?;
        let members = memberships::list(&mut tx, space_id).await?;
        let target = members
            .iter()
            .find(|member| member.user_id == user_id)
            .ok_or_else(|| StoreError::not_found("member", user_id))?;
        if matches!(target.role, Role::Admin | Role::Owner)
            && members
                .iter()
                .filter(|member| matches!(member.role, Role::Admin | Role::Owner))
                .count()
                <= 1
        {
            return Err(StoreError::Conflict(
                "the last space administrator cannot be removed".to_owned(),
            ));
        }
        memberships::delete(&mut tx, space_id, user_id).await?;
        tx.commit().await?;
        self.audit_platform(
            actor,
            Some(tenant_id),
            Some(space_id),
            "member.remove",
            &user_id.to_string(),
        )
        .await?;
        Ok(())
    }

    async fn audit_platform(
        &self,
        actor: UserId,
        tenant_id: Option<TenantId>,
        space_id: Option<SpaceId>,
        action: &str,
        resource: &str,
    ) -> Result<()> {
        sqlx::query(
            "INSERT INTO platform_audit_events
                 (user_id, tenant_id, space_id, action, resource)
             VALUES ($1, $2, $3, $4, $5)",
        )
        .bind(actor.into_inner())
        .bind(tenant_id.map(|value| value.into_inner()))
        .bind(space_id.map(|value| value.into_inner()))
        .bind(action)
        .bind(resource)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Registers a paired desktop executor. The caller returns the token once
    /// and stores only its hash.
    pub async fn register_device(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
        name: &str,
        platform: &str,
        executor_version: &str,
        capabilities: Value,
        token_hash: &str,
    ) -> Result<DeviceRow> {
        if !matches!(platform, "linux" | "macos" | "windows") {
            return Err(StoreError::Conflict(
                "unsupported device platform".to_owned(),
            ));
        }
        if name.trim().is_empty() || name.chars().count() > 120 {
            return Err(StoreError::Conflict(
                "device name must contain 1..120 characters".to_owned(),
            ));
        }
        let mut tx = self.begin_tenant(tenant_id).await?;
        let row = sqlx::query_as::<_, DeviceRow>(
            "INSERT INTO local_devices
                 (id, tenant_id, user_id, name, platform, executor_version,
                  token_hash, capabilities)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
             RETURNING id, tenant_id, user_id, name, platform,
                       executor_version, capabilities, status,
                       last_seen_at, created_at, revoked_at",
        )
        .bind(Uuid::new_v4())
        .bind(tenant_id.into_inner())
        .bind(user_id.into_inner())
        .bind(name.trim())
        .bind(platform)
        .bind(executor_version.trim())
        .bind(token_hash)
        .bind(capabilities)
        .fetch_one(tx.conn())
        .await?;
        tx.commit().await?;
        Ok(row)
    }

    /// Resolves a device token inside the tenant encoded in its public prefix.
    pub async fn authenticate_device(
        &self,
        tenant_id: TenantId,
        token_hash: &str,
    ) -> Result<Option<DeviceAuth>> {
        let mut tx = self.begin_tenant(tenant_id).await?;
        let row = sqlx::query_as::<_, DeviceAuth>(
            "SELECT id, tenant_id, user_id, status
               FROM local_devices
              WHERE tenant_id = $1 AND token_hash = $2",
        )
        .bind(tenant_id.into_inner())
        .bind(token_hash)
        .fetch_optional(tx.conn())
        .await?;
        tx.commit().await?;
        Ok(row)
    }

    /// Lists one user's devices.
    pub async fn list_devices(
        &self,
        tenant_id: TenantId,
        user_id: UserId,
    ) -> Result<Vec<DeviceRow>> {
        let mut tx = self.begin_tenant(tenant_id).await?;
        let rows = sqlx::query_as::<_, DeviceRow>(
            "SELECT id, tenant_id, user_id, name, platform, executor_version,
                    capabilities, status, last_seen_at, created_at, revoked_at
               FROM local_devices
              WHERE tenant_id = $1 AND user_id = $2
              ORDER BY created_at DESC",
        )
        .bind(tenant_id.into_inner())
        .bind(user_id.into_inner())
        .fetch_all(tx.conn())
        .await?;
        tx.commit().await?;
        Ok(rows)
    }

    /// Records a device-local workspace grant. Only the path digest is sent
    /// to the control plane; the executor retains the absolute path.
    #[allow(clippy::too_many_arguments)]
    pub async fn register_workspace_grant(
        &self,
        auth: &DeviceAuth,
        grant_id: Uuid,
        label: &str,
        path_hash: &str,
        access: &str,
    ) -> Result<()> {
        if !matches!(access, "read" | "read_write") {
            return Err(StoreError::Conflict(
                "workspace access must be read or read_write".to_owned(),
            ));
        }
        let tenant_id = TenantId::new(auth.tenant_id);
        let mut tx = self.begin_tenant(tenant_id).await?;
        sqlx::query(
            "INSERT INTO local_workspace_grants
                 (id, tenant_id, device_id, user_id, label, path_hash, access)
             VALUES ($1, $2, $3, $4, $5, $6, $7)
             ON CONFLICT (id) DO UPDATE
                SET label = EXCLUDED.label,
                    path_hash = EXCLUDED.path_hash,
                    access = EXCLUDED.access,
                    revoked_at = NULL
              WHERE local_workspace_grants.tenant_id = EXCLUDED.tenant_id
                AND local_workspace_grants.device_id = EXCLUDED.device_id
                AND local_workspace_grants.user_id = EXCLUDED.user_id",
        )
        .bind(grant_id)
        .bind(auth.tenant_id)
        .bind(auth.id)
        .bind(auth.user_id)
        .bind(label.trim())
        .bind(path_hash)
        .bind(access)
        .execute(tx.conn())
        .await?;
        sqlx::query(
            "UPDATE local_devices SET last_seen_at = now()
              WHERE tenant_id = $1 AND id = $2",
        )
        .bind(auth.tenant_id)
        .bind(auth.id)
        .execute(tx.conn())
        .await?;
        tx.commit().await?;
        Ok(())
    }

    /// Leases the oldest queued job for a device. A second poll does not
    /// receive the same job until its lease expires.
    pub async fn lease_local_job(&self, auth: &DeviceAuth, owner: &str) -> Result<Option<JobRow>> {
        if auth.status != "active" {
            return Ok(None);
        }
        let tenant_id = TenantId::new(auth.tenant_id);
        let mut tx = self.begin_tenant(tenant_id).await?;
        let row = sqlx::query_as::<_, JobRow>(
            "WITH next AS (
                 SELECT id
                   FROM local_executor_jobs
                  WHERE tenant_id = $1 AND device_id = $2
                    AND (status = 'queued'
                         OR (status = 'leased' AND lease_expires_at < now()))
                  ORDER BY created_at
                  FOR UPDATE SKIP LOCKED
                  LIMIT 1
             )
             UPDATE local_executor_jobs j
                SET status = 'leased',
                    lease_owner = $3,
                    lease_expires_at = now() + interval '90 seconds',
                    updated_at = now()
               FROM next
              WHERE j.id = next.id
             RETURNING j.id, j.tenant_id, j.space_id, j.device_id, j.user_id,
                       j.run_id, j.permission_mode, j.execution_target,
                       j.operation, j.status",
        )
        .bind(auth.tenant_id)
        .bind(auth.id)
        .bind(owner)
        .fetch_optional(tx.conn())
        .await?;
        sqlx::query(
            "UPDATE local_devices
                SET last_seen_at = now()
              WHERE tenant_id = $1 AND id = $2",
        )
        .bind(auth.tenant_id)
        .bind(auth.id)
        .execute(tx.conn())
        .await?;
        tx.commit().await?;
        Ok(row)
    }

    /// Completes a job only for the device that owns it.
    pub async fn complete_local_job(
        &self,
        auth: &DeviceAuth,
        job_id: Uuid,
        result: &LocalExecutorResult,
    ) -> Result<()> {
        let tenant_id = TenantId::new(auth.tenant_id);
        let mut tx = self.begin_tenant(tenant_id).await?;
        let failed = result.exit_code != Some(0) || result.timed_out;
        let changed = sqlx::query(
            "UPDATE local_executor_jobs
                SET status = $4,
                    result = $5,
                    error = CASE WHEN $4 = 'failed'
                                 THEN jsonb_build_object('message', $6)
                                 ELSE NULL END,
                    finished_at = now(),
                    updated_at = now()
              WHERE tenant_id = $1 AND id = $2 AND device_id = $3
                AND status IN ('leased', 'running')",
        )
        .bind(auth.tenant_id)
        .bind(job_id)
        .bind(auth.id)
        .bind(if failed { "failed" } else { "completed" })
        .bind(serde_json::to_value(result)?)
        .bind(if result.stderr.trim().is_empty() {
            "local operation failed"
        } else {
            result.stderr.as_str()
        })
        .execute(tx.conn())
        .await?
        .rows_affected();
        tx.commit().await?;
        if changed == 0 {
            return Err(StoreError::not_found("local_executor_job", job_id));
        }
        Ok(())
    }

    /// Enqueues one operation for the user's most recently active desktop and
    /// waits for its result. There is no fallback to a server-side daemon.
    pub async fn run_on_local_device(
        &self,
        tenant_id: TenantId,
        space_id: SpaceId,
        user_id: UserId,
        permission_mode: &str,
        operation: Value,
    ) -> Result<LocalExecutorResult> {
        let mode = PermissionMode::parse(permission_mode)
            .ok_or_else(|| StoreError::Conflict("unknown permission mode".to_owned()))?;
        let target = mode.required_target();
        let mut tx = self.begin_tenant(tenant_id).await?;
        let selected = sqlx::query_as::<_, (Uuid, Uuid)>(
            "SELECT d.id, g.id
               FROM local_devices d
               JOIN LATERAL (
                   SELECT id
                     FROM local_workspace_grants
                    WHERE tenant_id = d.tenant_id
                      AND device_id = d.id
                      AND user_id = d.user_id
                      AND revoked_at IS NULL
                    ORDER BY created_at DESC
                    LIMIT 1
               ) g ON true
              WHERE d.tenant_id = $1 AND d.user_id = $2
                AND d.status = 'active'
                AND d.last_seen_at > now() - interval '45 seconds'
              ORDER BY d.last_seen_at DESC
              LIMIT 1",
        )
        .bind(tenant_id.into_inner())
        .bind(user_id.into_inner())
        .fetch_optional(tx.conn())
        .await?;
        let (device_id, grant_id) = selected.ok_or_else(|| {
            StoreError::Conflict(
                "local_executor_offline: open the desktop app and authorize a workspace".to_owned(),
            )
        })?;
        let mut operation = operation;
        if let Some(object) = operation.as_object_mut() {
            object.insert(
                "workspace_grant_id".to_owned(),
                Value::String(grant_id.to_string()),
            );
        }
        let job_id = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO local_executor_jobs
                 (id, tenant_id, space_id, device_id, user_id,
                  permission_mode, execution_target, operation)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
        )
        .bind(job_id)
        .bind(tenant_id.into_inner())
        .bind(space_id.into_inner())
        .bind(device_id)
        .bind(user_id.into_inner())
        .bind(mode.as_str())
        .bind(target.as_str())
        .bind(operation)
        .execute(tx.conn())
        .await?;
        tx.commit().await?;
        for _ in 0..600 {
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            let mut tx = self.begin_tenant(tenant_id).await?;
            let row = sqlx::query_as::<_, (String, Option<Value>)>(
                "SELECT status, result
                   FROM local_executor_jobs
                  WHERE tenant_id = $1 AND id = $2",
            )
            .bind(tenant_id.into_inner())
            .bind(job_id)
            .fetch_one(tx.conn())
            .await?;
            tx.commit().await?;
            match row.0.as_str() {
                "completed" | "failed" => {
                    let result = row.1.ok_or_else(|| {
                        StoreError::Conflict("local executor returned no result".to_owned())
                    })?;
                    return Ok(serde_json::from_value(result)?);
                }
                "cancelled" => {
                    return Err(StoreError::Conflict(
                        "local operation was cancelled".to_owned(),
                    ));
                }
                _ => {}
            }
        }
        Err(StoreError::Conflict(
            "local_executor_timeout: the device did not complete the operation".to_owned(),
        ))
    }
}
