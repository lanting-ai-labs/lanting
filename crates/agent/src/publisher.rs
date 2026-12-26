//! Fan-out of freshly persisted run events.
//!
//! Events are always written to `run_events` first; publishing is the
//! notification that wakes up the gateways streaming a run (ADR 0003). Losing a
//! notification is therefore never fatal — a gateway that reconnects replays
//! from the log — which is why [`EventPublisher::publish`] returns nothing and
//! the Redis implementation only logs failures.

use std::sync::Mutex;

use async_trait::async_trait;
use lanting_types::{RunEvent, RunId};

use crate::cancel::event_channel;

/// Notifies subscribers that a run event was persisted.
#[async_trait]
pub trait EventPublisher: Send + Sync {
    /// Publishes `event`, which already carries its `seq`.
    async fn publish(&self, run_id: RunId, event: &RunEvent);
}

/// Publishes the JSON of a [`RunEvent`] on the Redis channel `run:{run_id}`.
pub struct RedisPublisher {
    client: redis::Client,
}

impl RedisPublisher {
    /// Wraps an existing Redis client.
    pub fn new(client: redis::Client) -> Self {
        Self { client }
    }

    /// Opens a client for `redis_url`.
    pub fn connect(redis_url: &str) -> Result<Self, redis::RedisError> {
        Ok(Self::new(redis::Client::open(redis_url)?))
    }
}

#[async_trait]
impl EventPublisher for RedisPublisher {
    async fn publish(&self, run_id: RunId, event: &RunEvent) {
        let payload = match serde_json::to_string(event) {
            Ok(payload) => payload,
            Err(err) => {
                tracing::warn!(run_id = %run_id, error = %err, "could not encode the run event for Redis");
                return;
            }
        };

        let mut conn = match self.client.get_multiplexed_async_connection().await {
            Ok(conn) => conn,
            Err(err) => {
                tracing::warn!(run_id = %run_id, error = %err, "could not reach Redis to publish a run event");
                return;
            }
        };

        let result: redis::RedisResult<i64> = redis::cmd("PUBLISH")
            .arg(event_channel(run_id))
            .arg(payload)
            .query_async(&mut conn)
            .await;
        if let Err(err) = result {
            tracing::warn!(run_id = %run_id, error = %err, "could not publish a run event to Redis");
        }
    }
}

/// Records published events in memory; used by tests.
#[derive(Default)]
pub struct MemoryPublisher {
    events: Mutex<Vec<(RunId, RunEvent)>>,
}

impl MemoryPublisher {
    /// Creates an empty publisher.
    pub fn new() -> Self {
        Self::default()
    }

    /// Every event published so far, in order.
    pub fn events(&self) -> Vec<(RunId, RunEvent)> {
        self.events
            .lock()
            .map(|events| events.clone())
            .unwrap_or_default()
    }

    /// The published events of one run, in order.
    pub fn events_of(&self, run_id: RunId) -> Vec<RunEvent> {
        self.events()
            .into_iter()
            .filter(|(id, _)| *id == run_id)
            .map(|(_, event)| event)
            .collect()
    }
}

#[async_trait]
impl EventPublisher for MemoryPublisher {
    async fn publish(&self, run_id: RunId, event: &RunEvent) {
        if let Ok(mut events) = self.events.lock() {
            events.push((run_id, event.clone()));
        }
    }
}

#[cfg(test)]
mod tests {
    use chrono::Utc;
    use lanting_types::{EventSeq, RunEventKind};
    use uuid::Uuid;

    use super::*;

    fn event(run_id: RunId, seq: i64) -> RunEvent {
        RunEvent {
            run_id,
            seq: EventSeq::new(seq),
            kind: RunEventKind::MessageDelta {
                text: format!("chunk-{seq}"),
            },
            created_at: Utc::now(),
        }
    }

    #[tokio::test]
    async fn the_memory_publisher_keeps_events_in_order() {
        let publisher = MemoryPublisher::new();
        let run_id = RunId::new(Uuid::from_u128(1));

        publisher.publish(run_id, &event(run_id, 1)).await;
        publisher.publish(run_id, &event(run_id, 2)).await;

        let published = publisher.events_of(run_id);
        assert_eq!(published.len(), 2);
        assert_eq!(published[0].seq, EventSeq::new(1));
        assert_eq!(published[1].seq, EventSeq::new(2));
    }

    #[tokio::test]
    async fn events_of_other_runs_are_not_mixed_in() {
        let publisher = MemoryPublisher::new();
        let first = RunId::new(Uuid::from_u128(1));
        let second = RunId::new(Uuid::from_u128(2));

        publisher.publish(first, &event(first, 1)).await;
        publisher.publish(second, &event(second, 1)).await;

        assert_eq!(publisher.events().len(), 2);
        assert_eq!(publisher.events_of(first).len(), 1);
    }
}
