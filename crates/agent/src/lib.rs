//! Agent runtime: the run loop of the lanting platform.
//!
//! The crate owns everything between "a run is queued" and "the assistant
//! message is persisted":
//!
//! * [`map`] — pure translation between the provider vocabulary
//!   (`lanting_provider::StreamEvent`) and the run event vocabulary
//!   (`lanting_types::RunEventKind`), the folding of a delta stream into the `parts` of
//!   a message, and the assembly of a [`lanting_provider::ChatRequest`];
//! * [`RunExecutor`] — drives one run: status transitions, batched event
//!   writes, publishing, cancellation, message folding;
//! * [`EventPublisher`] — fans freshly persisted events out to the gateways
//!   (Redis pub/sub in production, in memory in tests);
//! * [`CancelCheck`] — the cooperative cancellation markers;
//! * [`RunStorage`] — the storage seam, implemented by [`PgRunStorage`] on top
//!   of `lanting_store::Store::begin_tenant`.
//!
//! The event log is the protocol (ADR 0003): every state change is appended to
//! `run_events` before it is published, so a gateway can always replay what a
//! client missed.

pub mod cancel;
pub mod context;
mod error;
mod executor;
pub mod hooks;
pub mod map;
pub mod project_docs;
pub mod publisher;
pub mod quota;
pub mod resolver;
pub mod storage;

pub use cancel::{
    CANCEL_MARKER_TTL, CANCEL_POLL_INTERVAL, CancelCheck, CancelRegistry, cancel_key, event_channel,
};
pub use context::{ContextPlan, ContextPlanError, plan_context};
pub use error::AgentError;
pub use executor::{
    CODE_CANCELLED, CODE_CONTEXT_LENGTH_EXCEEDED, CODE_PROVIDER_ERROR, CODE_WORKSPACE_UNAVAILABLE,
    DEFAULT_BATCH_BYTES, DEFAULT_BATCH_DELAY, RunExecutor, RunOutcome, split_turn,
};
pub use hooks::{HookContext, HookEvent, HookExecutor, HookResult, NoHooks};
pub use map::{SessionContext, build_chat_request, fold_parts, map_stream_event};
pub use project_docs::{NoProjectDocs, ProjectDoc, ProjectDocContext, ProjectDocProvider};
pub use publisher::{EventPublisher, MemoryPublisher, RedisPublisher};
pub use quota::{ENV_QUOTA_MAX_RUNS_PER_DAY, Quota};
pub use resolver::ModelProviderResolver;
pub use storage::{
    HistoryMessage, NewAssistantMessage, NewUsageRecord, PgRunStorage, RunAgentRecord, RunRecord,
    RunStorage, StoredMessage,
};
