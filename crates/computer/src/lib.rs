//! Remote computer lifecycle management for the lanting platform.
//!
//! A remote computer is the cloud desktop a run executes its tools in: one
//! container, one persistent workspace volume, one row in `computers`
//! (migration `0004_computers.sql`, see `docs/adr/0010-remote-computer.md`).
//!
//! The crate is split along two seams:
//!
//! * [`ComputerRuntime`] hides *how* a container is started, stopped and
//!   inspected. [`DockerRuntime`] is the production implementation (bollard,
//!   Docker daemon); [`MemoryRuntime`] is the test double that records calls
//!   and never touches a daemon, so the lifecycle tests run on a laptop without
//!   Docker.
//! * [`ComputerStore`] hides *where* the row is persisted. [`PgComputerStore`]
//!   writes through `lanting_store::Store::begin_tenant`, so every statement
//!   runs inside the caller's tenant and the row level security policies of
//!   `computers` apply; the unit tests use an in-memory store.
//!
//! [`ComputerManager`] ties the two together and owns the state machine
//! `provisioning -> ready -> idle -> suspended -> destroyed`, the per-space
//! quota (`LANTING_MAX_COMPUTERS_PER_SPACE`, default 2) and the lease reaper
//! (`reap_expired`).

pub mod docker;
pub mod error;
pub mod manager;
pub mod memory;
pub mod microvm;
pub mod persistence;
pub mod runtime;
pub mod state;

pub use docker::DockerRuntime;
pub use error::ComputerError;
pub use lanting_store::ComputerState;
pub use manager::{
    ComputerManager, CreateComputer, DEFAULT_CPU_LIMIT, DEFAULT_IDLE_TIMEOUT, DEFAULT_IMAGE,
    DEFAULT_MEMORY_MB, DEFAULT_NAME, DEFAULT_TTL, ENV_MAX_COMPUTERS_PER_SPACE,
    max_computers_per_space_from_env,
};
pub use memory::{MemoryRuntime, RuntimeCall};
pub use microvm::{FirecrackerConfig, FirecrackerRuntime, runtime_from_env};
pub use persistence::{ComputerStore, NewComputer, PgComputerStore};
pub use runtime::{ComputerRuntime, Handle, Spec};
pub use state::{can_transition, transition};
