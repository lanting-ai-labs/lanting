//! Deterministic streaming baseline: first event latency and event throughput.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use lanting_agent::{
    CancelCheck, MemoryPublisher, NewAssistantMessage, NewUsageRecord, RunExecutor, RunRecord,
    RunStorage,
};
use lanting_provider::{
    ChatRequest, EmbedRequest, EventStream, ModelCapabilities, ModelProvider, ProviderError,
    StreamEvent,
};
use lanting_store::{ApprovalId, ApprovalStatus, StoreError};
use lanting_types::{
    EventSeq, MessageId, Part, Role, RunEventKind, RunId, RunStatus, SessionId, SpaceId, TenantId,
    UserId,
};
use serde_json::json;
use uuid::Uuid;

const DELTAS: usize = 2_000;

struct BenchProvider;

#[async_trait]
impl ModelProvider for BenchProvider {
    fn name(&self) -> &'static str {
        "benchmark"
    }

    fn capabilities(&self, _model: &str) -> ModelCapabilities {
        ModelCapabilities::conservative()
    }

    async fn stream_chat(&self, _request: ChatRequest) -> Result<EventStream, ProviderError> {
        let mut events = Vec::with_capacity(DELTAS + 3);
        events.push(StreamEvent::Started {
            model: "mock-model".to_owned(),
        });
        events.extend((0..DELTAS).map(|index| StreamEvent::TextDelta {
            text: format!("token-{index} "),
        }));
        events.push(StreamEvent::Usage {
            input_tokens: 32,
            output_tokens: DELTAS as u32,
        });
        events.push(StreamEvent::Finished {
            stop_reason: "stop".to_owned(),
        });
        Ok(Box::pin(futures_util::stream::iter(
            events.into_iter().map(Ok),
        )))
    }

    async fn embed(&self, _request: EmbedRequest) -> Result<Vec<Vec<f32>>, ProviderError> {
        Err(ProviderError::Unsupported("benchmark".to_owned()))
    }
}

struct NeverCancel;

#[async_trait]
impl CancelCheck for NeverCancel {
    async fn is_cancelled(&self, _run_id: RunId) -> bool {
        false
    }
}

struct BenchStorage {
    started: Instant,
    first_token: Mutex<Option<Duration>>,
    seq: Mutex<i64>,
}

#[async_trait]
impl RunStorage for BenchStorage {
    async fn load_run(&self, _tenant: TenantId, _run: RunId) -> Result<RunRecord, StoreError> {
        Ok(RunRecord {
            space_id: SpaceId::new(Uuid::from_u128(2)),
            session_id: SessionId::new(Uuid::from_u128(3)),
            project_id: None,
            session_title: "benchmark".to_owned(),
            parent_run_id: None,
            user_id: None,
            model: "mock-model".to_owned(),
            status: RunStatus::Streaming,
            provider: None,
            budget: json!({}),
            project_instructions: String::new(),
            workspace_instructions: String::new(),
            preferred_name: String::new(),
            occupation: String::new(),
            about_user: String::new(),
            custom_instructions: String::new(),
            response_style: String::new(),
            reference_saved_memories: true,
            save_memories: true,
            reference_chat_history: true,
            temporary: false,
            summary: None,
            summary_covered_messages: 0,
            agent: None,
            agent_id: None,
        })
    }

    async fn load_messages(
        &self,
        _tenant: TenantId,
        _session: SessionId,
        _offset: usize,
    ) -> Result<Vec<lanting_agent::StoredMessage>, StoreError> {
        Ok(vec![lanting_agent::StoredMessage {
            role: Role::User,
            parts: vec![Part::Text {
                text: "benchmark".to_owned(),
            }],
            run_id: Some(RunId::new(Uuid::from_u128(1))),
        }])
    }

    async fn set_status(
        &self,
        _tenant: TenantId,
        _run: RunId,
        _status: RunStatus,
        _error: Option<serde_json::Value>,
    ) -> Result<(), StoreError> {
        Ok(())
    }

    async fn append_events(
        &self,
        _tenant: TenantId,
        _run: RunId,
        kinds: &[RunEventKind],
    ) -> Result<Vec<EventSeq>, StoreError> {
        if kinds
            .iter()
            .any(|kind| matches!(kind, RunEventKind::MessageDelta { .. }))
        {
            let mut first = self.first_token.lock().unwrap();
            if first.is_none() {
                *first = Some(self.started.elapsed());
            }
        }
        let mut seq = self.seq.lock().unwrap();
        let mut output = Vec::with_capacity(kinds.len());
        for _ in kinds {
            *seq += 1;
            output.push(EventSeq::new(*seq));
        }
        Ok(output)
    }

    async fn insert_message(
        &self,
        _tenant: TenantId,
        _message: NewAssistantMessage,
    ) -> Result<MessageId, StoreError> {
        Ok(MessageId::new(Uuid::from_u128(9)))
    }

    async fn insert_usage(
        &self,
        _tenant: TenantId,
        _usage: NewUsageRecord,
    ) -> Result<(), StoreError> {
        Ok(())
    }

    async fn create_approval(
        &self,
        _tenant: TenantId,
        _run: RunId,
        _approval: lanting_agent::storage::NewApprovalRecord,
    ) -> Result<lanting_agent::storage::ApprovalRecord, StoreError> {
        Ok(lanting_agent::storage::ApprovalRecord {
            id: ApprovalId::new(Uuid::from_u128(10)),
            tool_call_id: "unused".to_owned(),
            status: ApprovalStatus::Approved,
        })
    }

    async fn approval_status(
        &self,
        _tenant: TenantId,
        _run: RunId,
        _tool_call_id: &str,
    ) -> Result<Option<ApprovalStatus>, StoreError> {
        Ok(None)
    }

    async fn load_memories(
        &self,
        _tenant: TenantId,
        _space: SpaceId,
        _user: Option<UserId>,
        _query: &str,
    ) -> Result<Vec<String>, StoreError> {
        Ok(Vec::new())
    }

    async fn load_chat_history(
        &self,
        _tenant: TenantId,
        _space: SpaceId,
        _exclude_session: SessionId,
        _query: &str,
    ) -> Result<Vec<lanting_agent::storage::HistoryMessage>, StoreError> {
        Ok(Vec::new())
    }

    async fn insert_memory(
        &self,
        _tenant: TenantId,
        _space: SpaceId,
        _session: SessionId,
        _user: Option<UserId>,
        _content: &str,
    ) -> Result<(), StoreError> {
        Ok(())
    }

    async fn set_session_title_if_empty(
        &self,
        _tenant: TenantId,
        _session: SessionId,
        _title: &str,
    ) -> Result<bool, StoreError> {
        Ok(false)
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let started = Instant::now();
    let storage = BenchStorage {
        started,
        first_token: Mutex::new(None),
        seq: Mutex::new(0),
    };
    let executor = RunExecutor::new(
        Arc::new(BenchProvider),
        Arc::new(MemoryPublisher::new()),
        Arc::new(NeverCancel),
    )
    .with_batch(Duration::from_millis(1), 1_024);
    let outcome = executor
        .execute(
            &storage,
            RunId::new(Uuid::from_u128(1)),
            TenantId::new(Uuid::from_u128(1)),
        )
        .await
        .expect("benchmark run succeeds");
    let total = started.elapsed();
    let first = storage.first_token.lock().unwrap().unwrap_or(total);
    let report = json!({
        "deltas": DELTAS,
        "events": outcome.events,
        "first_token_ms": first.as_secs_f64() * 1000.0,
        "total_ms": total.as_secs_f64() * 1000.0,
        "events_per_second": outcome.events as f64 / total.as_secs_f64().max(f64::EPSILON)
    });
    println!("{}", serde_json::to_string_pretty(&report).unwrap());
}
