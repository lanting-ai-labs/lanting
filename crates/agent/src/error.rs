//! Errors the executor itself can fail with.
//!
//! Provider and cancellation failures are not errors: they are normal outcomes
//! of a run and are recorded as `run_error` events. Only storage failures leave
//! the executor, because there is no way to report them through the run any
//! more.

use thiserror::Error;

/// An execution failure that prevented the run from being recorded.
#[derive(Debug, Error)]
pub enum AgentError {
    /// A database operation failed.
    #[error("storage error: {0}")]
    Storage(#[from] lanting_store::StoreError),
}
