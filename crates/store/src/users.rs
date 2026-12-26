//! Repository helpers for global user accounts.

use lanting_types::UserId;
use uuid::Uuid;

use crate::error::{Result, StoreError};
use crate::models::UserRow;
use crate::tx::TenantTx;

/// Finds a user by normalized email.
pub async fn find_by_email(tx: &mut TenantTx<'_>, email: &str) -> Result<Option<UserRow>> {
    let row = sqlx::query_as::<_, UserRow>(
        "SELECT id, email, display_name, created_at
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
        "SELECT id, email, display_name, created_at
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
         RETURNING id, email, display_name, created_at",
    )
    .bind(id.into_inner())
    .bind(email)
    .bind(display_name)
    .fetch_one(tx.conn())
    .await?;
    Ok(row)
}
