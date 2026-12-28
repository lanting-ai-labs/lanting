//! Repository helpers for global user accounts.

use lanting_types::UserId;
use serde_json::Value;
use uuid::Uuid;

use crate::error::{Result, StoreError};
use crate::models::UserRow;
use crate::tx::TenantTx;

/// Finds a user by normalized email.
pub async fn find_by_email(tx: &mut TenantTx<'_>, email: &str) -> Result<Option<UserRow>> {
    let row = sqlx::query_as::<_, UserRow>(
        "SELECT id, email, display_name, preferences, created_at
           FROM users
          WHERE email = $1",
    )
    .bind(email.trim().to_ascii_lowercase())
    .fetch_optional(tx.conn())
    .await?;
    Ok(row)
}

/// Finds a user by id.
pub async fn get(tx: &mut TenantTx<'_>, user_id: UserId) -> Result<UserRow> {
    let row = sqlx::query_as::<_, UserRow>(
        "SELECT id, email, display_name, preferences, created_at
           FROM users
          WHERE id = $1",
    )
    .bind(user_id.into_inner())
    .fetch_optional(tx.conn())
    .await?;
    row.ok_or_else(|| StoreError::not_found("user", user_id))
}

/// Creates a user by email, or returns the existing account.
pub async fn upsert_by_email(
    tx: &mut TenantTx<'_>,
    email: &str,
    display_name: &str,
) -> Result<UserRow> {
    let id = UserId::new(Uuid::new_v4());
    let email = email.trim().to_ascii_lowercase();
    let display_name = display_name.trim();
    let display_name = if display_name.is_empty() {
        email.clone()
    } else {
        display_name.to_owned()
    };
    let row = sqlx::query_as::<_, UserRow>(
        "INSERT INTO users (id, email, display_name)
         VALUES ($1, $2, $3)
         ON CONFLICT (email) DO UPDATE
            SET display_name = CASE
                WHEN users.display_name = '' THEN EXCLUDED.display_name
                ELSE users.display_name
            END
         RETURNING id, email, display_name, preferences, created_at",
    )
    .bind(id.into_inner())
    .bind(email)
    .bind(display_name)
    .fetch_one(tx.conn())
    .await?;
    Ok(row)
}

/// Updates the caller's display name and/or preference object.
pub async fn update_profile(
    tx: &mut TenantTx<'_>,
    user_id: UserId,
    display_name: Option<&str>,
    preferences: Option<Value>,
) -> Result<UserRow> {
    let row = sqlx::query_as::<_, UserRow>(
        "UPDATE users
            SET display_name = COALESCE($2, display_name),
                preferences = COALESCE($3, preferences)
          WHERE id = $1
         RETURNING id, email, display_name, preferences, created_at",
    )
    .bind(user_id.into_inner())
    .bind(display_name)
    .bind(preferences)
    .fetch_optional(tx.conn())
    .await?;
    row.ok_or_else(|| StoreError::not_found("user", user_id))
}

/// Updates the identity fields synchronized from an external directory.
pub async fn update_identity(
    tx: &mut TenantTx<'_>,
    user_id: UserId,
    email: &str,
    display_name: &str,
) -> Result<UserRow> {
    let email = email.trim().to_ascii_lowercase();
    let display_name = display_name.trim().to_owned();
    let display_name = if display_name.is_empty() {
        email.clone()
    } else {
        display_name
    };
    let row = sqlx::query_as::<_, UserRow>(
        "UPDATE users
            SET email = $2, display_name = $3
          WHERE id = $1
         RETURNING id, email, display_name, preferences, created_at",
    )
    .bind(user_id.into_inner())
    .bind(&email)
    .bind(&display_name)
    .fetch_optional(tx.conn())
    .await?;
    row.ok_or_else(|| StoreError::not_found("user", user_id))
}

/// Deletes a global user account; tenant-scoped rows cascade.
pub async fn delete(tx: &mut TenantTx<'_>, user_id: UserId) -> Result<()> {
    let deleted = sqlx::query("DELETE FROM users WHERE id = $1")
        .bind(user_id.into_inner())
        .execute(tx.conn())
        .await?
        .rows_affected();
    if deleted == 0 {
        return Err(StoreError::not_found("user", user_id));
    }
    Ok(())
}
