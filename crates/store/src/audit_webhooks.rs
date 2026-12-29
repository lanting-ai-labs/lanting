//! Durable workspace audit webhook configuration and delivery outbox.

use chrono::{DateTime, Duration as ChronoDuration, Utc};
use lanting_types::{SpaceId, UserId};
use uuid::Uuid;

use crate::error::{Result, StoreError};
use crate::models::{AuditEventRow, AuditWebhookDeliveryRow, AuditWebhookRow};
use crate::tx::TenantTx;

/// Maximum number of delivery attempts before an event is abandoned.
pub const MAX_DELIVERY_ATTEMPTS: i32 = 8;
const DELIVERY_LEASE_SECONDS: i64 = 60;
const MAX_ERROR_CHARS: usize = 1000;

const WEBHOOK_COLUMNS: &str = "
    tenant_id,
    space_id,
    enabled,
    endpoint,
    secret_ciphertext,
    secret_nonce,
    created_by_user_id,
    created_at,
    updated_at,
    last_delivery_at,
    last_error,
    consecutive_failures
";

const DELIVERY_COLUMNS: &str = "
    d.id,
    d.tenant_id,
    d.space_id,
    d.audit_event_id,
    w.endpoint,
    w.secret_ciphertext,
    w.secret_nonce,
    e.user_id,
    e.action,
    e.resource,
    e.metadata,
    e.created_at AS event_created_at,
    d.attempts,
    d.next_attempt_at,
    d.delivered_at,
    d.failed_at,
    d.last_http_status,
    d.last_error,
    d.created_at
";

/// Fields required to create or update a workspace audit webhook.
#[derive(Clone, Debug)]
pub struct NewAuditWebhook<'a> {
    /// Workspace receiving the stream.
    pub space_id: SpaceId,
    /// Whether new events should be queued.
    pub enabled: bool,
    /// Validated destination URL.
    pub endpoint: &'a str,
    /// Sealed HMAC signing secret.
    pub secret_ciphertext: &'a [u8],
    /// AEAD nonce for the signing secret.
    pub secret_nonce: &'a [u8],
    /// Administrator configuring the webhook.
    pub created_by_user_id: UserId,
}

/// Loads one workspace webhook configuration.
pub async fn get(tx: &mut TenantTx<'_>, space_id: SpaceId) -> Result<Option<AuditWebhookRow>> {
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, AuditWebhookRow>(&format!(
        "SELECT {WEBHOOK_COLUMNS}
           FROM audit_webhooks
          WHERE tenant_id = $1 AND space_id = $2"
    ))
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .fetch_optional(tx.conn())
    .await?;
    Ok(row)
}

/// Creates or updates a webhook configuration.
pub async fn upsert(tx: &mut TenantTx<'_>, new: NewAuditWebhook<'_>) -> Result<AuditWebhookRow> {
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, AuditWebhookRow>(&format!(
        "INSERT INTO audit_webhooks
             (tenant_id, space_id, enabled, endpoint, secret_ciphertext,
              secret_nonce, created_by_user_id)
         VALUES ($1, $2, $3, $4, $5, $6, $7)
         ON CONFLICT (tenant_id, space_id) DO UPDATE
            SET enabled = EXCLUDED.enabled,
                endpoint = EXCLUDED.endpoint,
                secret_ciphertext = EXCLUDED.secret_ciphertext,
                secret_nonce = EXCLUDED.secret_nonce,
                updated_at = now()
         RETURNING {WEBHOOK_COLUMNS}"
    ))
    .bind(tenant_id.into_inner())
    .bind(new.space_id.into_inner())
    .bind(new.enabled)
    .bind(new.endpoint)
    .bind(new.secret_ciphertext)
    .bind(new.secret_nonce)
    .bind(new.created_by_user_id.into_inner())
    .fetch_one(tx.conn())
    .await?;
    Ok(row)
}

/// Replaces the encrypted signing secret of an existing webhook.
pub async fn rotate_secret(
    tx: &mut TenantTx<'_>,
    space_id: SpaceId,
    ciphertext: &[u8],
    nonce: &[u8],
) -> Result<AuditWebhookRow> {
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, AuditWebhookRow>(&format!(
        "UPDATE audit_webhooks
            SET secret_ciphertext = $3,
                secret_nonce = $4,
                updated_at = now()
          WHERE tenant_id = $1 AND space_id = $2
         RETURNING {WEBHOOK_COLUMNS}"
    ))
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .bind(ciphertext)
    .bind(nonce)
    .fetch_optional(tx.conn())
    .await?
    .ok_or_else(|| StoreError::not_found("audit webhook", space_id))?;
    Ok(row)
}

/// Removes queued deliveries, used when streaming is disabled.
pub async fn delete_pending(tx: &mut TenantTx<'_>, space_id: SpaceId) -> Result<u64> {
    let tenant_id = tx.tenant_id();
    let deleted = sqlx::query(
        "DELETE FROM audit_webhook_deliveries
          WHERE tenant_id = $1 AND space_id = $2 AND delivered_at IS NULL",
    )
    .bind(tenant_id.into_inner())
    .bind(space_id.into_inner())
    .execute(tx.conn())
    .await?
    .rows_affected();
    Ok(deleted)
}

/// Queues one audit event when streaming is enabled.
pub async fn enqueue_event(tx: &mut TenantTx<'_>, event: &AuditEventRow) -> Result<bool> {
    let queued = sqlx::query(
        "INSERT INTO audit_webhook_deliveries
             (id, tenant_id, space_id, audit_event_id)
         SELECT $1, $2, $3, $4
           FROM audit_webhooks
          WHERE tenant_id = $2 AND space_id = $3 AND enabled
         ON CONFLICT (tenant_id, audit_event_id) DO NOTHING",
    )
    .bind(Uuid::new_v4())
    .bind(event.tenant_id.into_inner())
    .bind(event.space_id.into_inner())
    .bind(event.id)
    .execute(tx.conn())
    .await?
    .rows_affected()
        == 1;
    Ok(queued)
}

/// Claims the oldest due delivery and leases it for one minute.
pub async fn claim_due(
    tx: &mut TenantTx<'_>,
    now: DateTime<Utc>,
) -> Result<Option<AuditWebhookDeliveryRow>> {
    let tenant_id = tx.tenant_id();
    let mut row = sqlx::query_as::<_, AuditWebhookDeliveryRow>(&format!(
        "SELECT {DELIVERY_COLUMNS}
           FROM audit_webhook_deliveries AS d
           JOIN audit_webhooks AS w
             ON w.tenant_id = d.tenant_id AND w.space_id = d.space_id
           JOIN audit_events AS e
             ON e.id = d.audit_event_id AND e.tenant_id = d.tenant_id
          WHERE d.tenant_id = $1
            AND w.enabled
            AND d.delivered_at IS NULL
            AND d.failed_at IS NULL
            AND d.next_attempt_at <= $2
          ORDER BY d.created_at, d.id
          LIMIT 1
          FOR UPDATE OF d SKIP LOCKED"
    ))
    .bind(tenant_id.into_inner())
    .bind(now)
    .fetch_optional(tx.conn())
    .await?;
    let Some(row) = row.as_mut() else {
        return Ok(None);
    };
    let lease_until = now + ChronoDuration::seconds(DELIVERY_LEASE_SECONDS);
    sqlx::query(
        "UPDATE audit_webhook_deliveries
            SET attempts = attempts + 1,
                next_attempt_at = $2
          WHERE tenant_id = $1 AND id = $3",
    )
    .bind(tenant_id.into_inner())
    .bind(lease_until)
    .bind(row.id)
    .execute(tx.conn())
    .await?;
    row.attempts += 1;
    row.next_attempt_at = lease_until;
    Ok(Some(row.clone()))
}

/// Marks one claimed delivery successful and resets webhook failure health.
pub async fn mark_delivered(
    tx: &mut TenantTx<'_>,
    delivery: &AuditWebhookDeliveryRow,
    status: i32,
    now: DateTime<Utc>,
) -> Result<()> {
    let tenant_id = tx.tenant_id();
    sqlx::query(
        "UPDATE audit_webhook_deliveries
            SET delivered_at = $3,
                next_attempt_at = $3,
                last_http_status = $4,
                last_error = NULL
          WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tenant_id.into_inner())
    .bind(delivery.id)
    .bind(now)
    .bind(status)
    .execute(tx.conn())
    .await?;
    sqlx::query(
        "UPDATE audit_webhooks
            SET last_delivery_at = $3,
                last_error = NULL,
                consecutive_failures = 0,
                updated_at = $3
          WHERE tenant_id = $1 AND space_id = $2",
    )
    .bind(tenant_id.into_inner())
    .bind(delivery.space_id.into_inner())
    .bind(now)
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// Records a failed attempt and schedules retry or terminal failure.
pub async fn mark_failed(
    tx: &mut TenantTx<'_>,
    delivery: &AuditWebhookDeliveryRow,
    status: Option<i32>,
    error: &str,
    now: DateTime<Utc>,
) -> Result<()> {
    let tenant_id = tx.tenant_id();
    let error = truncate_error(error);
    let failed_at = (delivery.attempts >= MAX_DELIVERY_ATTEMPTS).then_some(now);
    let next_attempt_at = failed_at
        .unwrap_or_else(|| now + ChronoDuration::seconds(retry_delay_seconds(delivery.attempts)));
    sqlx::query(
        "UPDATE audit_webhook_deliveries
            SET next_attempt_at = $3,
                failed_at = $4,
                last_http_status = $5,
                last_error = $6
          WHERE tenant_id = $1 AND id = $2",
    )
    .bind(tenant_id.into_inner())
    .bind(delivery.id)
    .bind(next_attempt_at)
    .bind(failed_at)
    .bind(status)
    .bind(&error)
    .execute(tx.conn())
    .await?;
    sqlx::query(
        "UPDATE audit_webhooks
            SET last_error = $3,
                consecutive_failures = consecutive_failures + 1,
                updated_at = $4
          WHERE tenant_id = $1 AND space_id = $2",
    )
    .bind(tenant_id.into_inner())
    .bind(delivery.space_id.into_inner())
    .bind(&error)
    .bind(now)
    .execute(tx.conn())
    .await?;
    Ok(())
}

/// Loads one outbox row joined with its current endpoint and event.
pub async fn get_delivery(
    tx: &mut TenantTx<'_>,
    id: Uuid,
) -> Result<Option<AuditWebhookDeliveryRow>> {
    let tenant_id = tx.tenant_id();
    let row = sqlx::query_as::<_, AuditWebhookDeliveryRow>(&format!(
        "SELECT {DELIVERY_COLUMNS}
           FROM audit_webhook_deliveries AS d
           JOIN audit_webhooks AS w
             ON w.tenant_id = d.tenant_id AND w.space_id = d.space_id
           JOIN audit_events AS e
             ON e.id = d.audit_event_id AND e.tenant_id = d.tenant_id
          WHERE d.tenant_id = $1 AND d.id = $2"
    ))
    .bind(tenant_id.into_inner())
    .bind(id)
    .fetch_optional(tx.conn())
    .await?;
    Ok(row)
}

/// Deletes completed or terminally failed deliveries older than `cutoff`.
pub async fn purge_old(tx: &mut TenantTx<'_>, cutoff: DateTime<Utc>) -> Result<u64> {
    let tenant_id = tx.tenant_id();
    let deleted = sqlx::query(
        "DELETE FROM audit_webhook_deliveries
          WHERE tenant_id = $1
            AND (delivered_at < $2 OR failed_at < $2)",
    )
    .bind(tenant_id.into_inner())
    .bind(cutoff)
    .execute(tx.conn())
    .await?
    .rows_affected();
    Ok(deleted)
}

fn retry_delay_seconds(attempts: i32) -> i64 {
    let exponent = attempts.clamp(0, 10) as u32;
    (5_i64 * (1_i64 << exponent)).min(3600)
}

fn truncate_error(error: &str) -> String {
    error.chars().take(MAX_ERROR_CHARS).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retry_backoff_is_bounded_and_increasing() {
        assert_eq!(retry_delay_seconds(0), 5);
        assert_eq!(retry_delay_seconds(1), 10);
        assert_eq!(retry_delay_seconds(7), 640);
        assert_eq!(retry_delay_seconds(10), 3600);
    }

    #[test]
    fn delivery_errors_are_truncated_on_character_boundaries() {
        let error = "错".repeat(MAX_ERROR_CHARS + 10);
        assert_eq!(truncate_error(&error).chars().count(), MAX_ERROR_CHARS);
    }
}
