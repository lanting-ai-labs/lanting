//! Read side of the append only event log.

use lanting_types::{EventSeq, RunId};

use crate::error::Result;
use crate::models::EventRow;
use crate::tx::TenantTx;

/// The maximum number of events a single [`list_from`] call returns.
pub const MAX_LIST_LIMIT: i64 = 1_000;

/// Lists the events of a run starting at `from_seq` (inclusive), in sequence
/// order.
///
/// This is the primitive the SSE endpoint tails with: remember the last seen
/// sequence number and call again with `from_seq = last + 1`.
pub async fn list_from(
    tx: &mut TenantTx<'_>,
    run_id: RunId,
    from_seq: EventSeq,
    limit: i64,
) -> Result<Vec<EventRow>> {
    let tenant_id = tx.tenant_id();
    let limit = limit.clamp(1, MAX_LIST_LIMIT);

    let rows = sqlx::query_as::<_, EventRow>(
        "SELECT * FROM run_events
          WHERE tenant_id = $1 AND run_id = $2 AND seq >= $3
          ORDER BY seq
          LIMIT $4",
    )
    .bind(tenant_id.into_inner())
    .bind(run_id.into_inner())
    .bind(from_seq.into_inner())
    .bind(limit)
    .fetch_all(tx.conn())
    .await?;

    Ok(rows)
}
