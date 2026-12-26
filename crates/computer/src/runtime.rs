//! The container runtime seam.
//!
//! Everything the manager needs from the container platform goes through
//! [`ComputerRuntime`]. The production implementation is
//! [`DockerRuntime`](crate::DockerRuntime); tests use
//! [`MemoryRuntime`](crate::MemoryRuntime), so the lifecycle logic is verified
//! without a Docker daemon.

use async_trait::async_trait;
use lanting_store::ComputerState;

use crate::error::ComputerError;

/// Everything needed to start one remote computer container.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Spec {
    /// Identifier of the computer; also the container name, so a handle can
    /// always be reconstructed from the `computers` row without storing the
    /// container id in the database.
    pub id: String,
    /// Human readable name (used for labels).
    pub name: String,
    /// Container image to run.
    pub image: String,
    /// CPU limit in whole cores.
    pub cpu_limit: i32,
    /// Memory limit in MiB.
    pub memory_mb: i32,
    /// Key of the persistent workspace volume mounted at `/workspace`.
    pub volume_key: String,
}

/// Handle of a running container.
///
/// The id is the computer id: containers are named after the computer, so the
/// handle never has to be persisted next to the row.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Handle {
    /// Container name / computer id.
    pub id: String,
}

impl Handle {
    /// Wraps a container name.
    pub fn new(id: impl Into<String>) -> Self {
        Self { id: id.into() }
    }

    /// The container name.
    pub fn as_str(&self) -> &str {
        &self.id
    }
}

/// Starts, stops and inspects remote computer containers.
///
/// The three methods mirror the container platform primitives; the state
/// machine itself lives in [`crate::state`], not here. `stop` takes
/// `keep_volume` because deleting a computer stops the container but keeps the
/// workspace volume, while a hard reclaim may drop it.
#[async_trait]
pub trait ComputerRuntime: Send + Sync {
    /// Creates and starts the container described by `spec`.
    async fn start(&self, spec: &Spec) -> Result<Handle, ComputerError>;

    /// Stops the container; `keep_volume` keeps the workspace volume.
    async fn stop(&self, handle: &Handle, keep_volume: bool) -> Result<(), ComputerError>;

    /// Reports the container state in the lifecycle vocabulary.
    async fn status(&self, handle: &Handle) -> Result<ComputerState, ComputerError>;
}
