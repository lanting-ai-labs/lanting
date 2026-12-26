# Performance baseline

`scripts/perf-baseline.sh` records two repeatable local baselines:

- `crates/agent/examples/stream_benchmark.rs`: 2,000 provider deltas through
  `RunExecutor` with an in-memory storage seam and 1 ms / 1 KiB batching;
- the complete NSH client test suite (including native nshm build on a cold
  run).

Example run on a Linux development host (2026-12):

```json
{
  "deltas": 2000,
  "events": 2003,
  "events_per_second": 1523652.75,
  "first_token_ms": 0.195,
  "total_ms": 1.315
}
```

The client suite took 1.913 s once the native runner was warm; a cold nshm
build is intentionally excluded from steady-state comparisons.

These numbers measure runtime bookkeeping, not model network latency. Compare
commits on the same host and treat production SLOs (first token, SSE
throughput, long-session frame rate) as deployment measurements over real
providers and devices.
