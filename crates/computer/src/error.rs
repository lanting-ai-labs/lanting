//! Error type of the computer lifecycle crate.

use lanting_store::{ComputerId, ComputerState, StoreError};
use thiserror::Error;

/// Everything a [`ComputerManager`](crate::ComputerManager) or a
/// [`ComputerRuntime`](crate::ComputerRuntime) can fail with.
#[derive(Debug, Error)]
pub enum ComputerError {
    /// The computer does not exist in the caller's tenant.
    #[error("computer {0} not found")]
    NotFound(ComputerId),

    /// The requested transition is not part of the lifecycle state machine
    /// (`crate::state::can_transition`).
    #[error("illegal computer state transition: {} -> {}", from.as_db(), to.as_db())]
    IllegalTransition {
        /// State the computer is in.
        from: ComputerState,
        /// State that was requested.
        to: ComputerState,
    },

    /// The space already has the maximum number of live computers.
    #[error("computer quota exceeded: at most {limit} computers per space")]
    QuotaExceeded {
        /// The configured limit (`LANTING_MAX_COMPUTERS_PER_SPACE`).
        limit: usize,
    },

    /// The requested spec is unusable (non-positive cpu or memory).
    #[error("invalid computer spec: {0}")]
    InvalidSpec(String),

    /// The container runtime (Docker daemon) failed or is unavailable.
    #[error("computer runtime error: {0}")]
    Runtime(String),

    /// The storage layer failed.
    #[error(transparent)]
    Store(#[from] StoreError),
}
