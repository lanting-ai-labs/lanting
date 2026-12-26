//! In-memory [`ComputerRuntime`] used by the unit tests.
//!
//! It records every call so a test can assert that a lifecycle operation
//! really drove the runtime (`start` on create, `stop` with `keep_volume` on
//! delete / suspend) without a Docker daemon.

use std::sync::Mutex;

use async_trait::async_trait;
use lanting_store::ComputerState;

use crate::error::ComputerError;
use crate::runtime::{ComputerRuntime, Handle, Spec};

/// One recorded runtime call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RuntimeCall {
    /// `start` was called with these fields.
    Start {
        /// Computer id / container name.
        id: String,
        /// Container image.
        image: String,
        /// CPU limit in cores.
        cpu_limit: i32,
        /// Memory limit in MiB.
        memory_mb: i32,
        /// Workspace volume key.
        volume_key: String,
    },
    /// `stop` was called with this `keep_volume` flag.
    Stop {
        /// Container name.
        handle: String,
        /// Whether the workspace volume was kept.
        keep_volume: bool,
    },
    /// `status` was called.
    Status {
        /// Container name.
        handle: String,
    },
}

/// A [`ComputerRuntime`] that records calls in memory.
#[derive(Default)]
pub struct MemoryRuntime {
    calls: Mutex<Vec<RuntimeCall>>,
}

impl MemoryRuntime {
    /// Creates an empty recorder.
    pub fn new() -> Self {
        Self::default()
    }

    /// A snapshot of every recorded call, in order.
    pub fn calls(&self) -> Vec<RuntimeCall> {
        self.calls
            .lock()
            .expect("runtime call log poisoned")
            .clone()
    }

    /// Number of `start` calls.
    pub fn starts(&self) -> usize {
        self.calls()
            .iter()
            .filter(|call| matches!(call, RuntimeCall::Start { .. }))
            .count()
    }

    /// Number of `stop` calls.
    pub fn stops(&self) -> usize {
        self.calls()
            .iter()
            .filter(|call| matches!(call, RuntimeCall::Stop { .. }))
            .count()
    }
}

#[async_trait]
impl ComputerRuntime for MemoryRuntime {
    async fn start(&self, spec: &Spec) -> Result<Handle, ComputerError> {
        self.calls
            .lock()
            .expect("runtime call log poisoned")
            .push(RuntimeCall::Start {
                id: spec.id.clone(),
                image: spec.image.clone(),
                cpu_limit: spec.cpu_limit,
                memory_mb: spec.memory_mb,
                volume_key: spec.volume_key.clone(),
            });
        Ok(Handle::new(spec.id.clone()))
    }

    async fn stop(&self, handle: &Handle, keep_volume: bool) -> Result<(), ComputerError> {
        self.calls
            .lock()
            .expect("runtime call log poisoned")
            .push(RuntimeCall::Stop {
                handle: handle.id.clone(),
                keep_volume,
            });
        Ok(())
    }

    async fn status(&self, handle: &Handle) -> Result<ComputerState, ComputerError> {
        self.calls
            .lock()
            .expect("runtime call log poisoned")
            .push(RuntimeCall::Status {
                handle: handle.id.clone(),
            });
        Ok(ComputerState::Ready)
    }
}
