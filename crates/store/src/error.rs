//! Error type shared by every repository function.

use std::fmt::Display;

use thiserror::Error;

/// Convenience alias used across the crate.
pub type Result<T> = std::result::Result<T, StoreError>;

/// Everything the storage layer can fail with.
#[derive(Debug, Error)]
pub enum StoreError {
    /// The row does not exist, or it exists in another tenant and is hidden by
    /// row level security.
    #[error("{entity} {id} not found")]
    NotFound {
        /// Table or entity name, e.g. `session`.
        entity: &'static str,
        /// Identifier that was looked up.
        id: String,
    },

    /// A uniqueness or reference constraint rejected the write, e.g. a
    /// duplicate step index for a run.
    #[error("conflict: {0}")]
    Conflict(String),

    /// The database rejected or could not serve the statement.
    #[error("database error: {0}")]
    Db(sqlx::Error),

    /// A value could not be encoded as JSON.
    #[error("could not encode value: {0}")]
    Encode(#[from] serde_json::Error),

    /// A migration could not be loaded or applied.
    #[error("migration error: {0}")]
    Migration(#[from] sqlx::migrate::MigrateError),

    /// A credential hash could not be encoded or verified.
    #[error("cryptographic operation failed: {0}")]
    Crypto(String),
}

impl StoreError {
    /// Builds a [`StoreError::NotFound`].
    pub fn not_found(entity: &'static str, id: impl Display) -> Self {
        Self::NotFound {
            entity,
            id: id.to_string(),
        }
    }

    /// Returns `true` for [`StoreError::NotFound`].
    pub fn is_not_found(&self) -> bool {
        matches!(self, Self::NotFound { .. })
    }

    /// Returns `true` for [`StoreError::Conflict`].
    pub fn is_conflict(&self) -> bool {
        matches!(self, Self::Conflict(_))
    }
}

impl From<sqlx::Error> for StoreError {
    fn from(err: sqlx::Error) -> Self {
        if let sqlx::Error::Database(db) = &err {
            // 23505 unique_violation, 23503 foreign_key_violation, 23514
            // check_violation: all of them mean the caller asked for a state
            // the schema refuses.
            if matches!(
                db.code().as_deref(),
                Some("23505") | Some("23503") | Some("23514")
            ) {
                return Self::Conflict(db.message().to_owned());
            }
        }
        Self::Db(err)
    }
}
