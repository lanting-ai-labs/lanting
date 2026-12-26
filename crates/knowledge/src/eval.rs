//! Retrieval evaluation metrics for the knowledge benchmark set.

use serde::{Deserialize, Serialize};

/// One retrieval evaluation case.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct EvalCase {
    /// Query text.
    pub query: String,
    /// Relevant document ids.
    pub relevant_document_ids: Vec<String>,
    /// Ranked document ids returned by retrieval.
    pub ranked_document_ids: Vec<String>,
    /// Request latency in milliseconds.
    pub latency_ms: u64,
}

/// Aggregate benchmark result.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct EvalReport {
    /// Number of cases.
    pub cases: usize,
    /// Mean Recall@K.
    pub recall_at_k: f64,
    /// Mean reciprocal rank.
    pub mrr: f64,
    /// 95th percentile latency in milliseconds.
    pub p95_latency_ms: u64,
}

/// Computes Recall@K, MRR and p95 latency.
pub fn evaluate(cases: &[EvalCase], k: usize) -> EvalReport {
    if cases.is_empty() {
        return EvalReport {
            cases: 0,
            recall_at_k: 0.0,
            mrr: 0.0,
            p95_latency_ms: 0,
        };
    }

    let mut recall_sum = 0.0;
    let mut mrr_sum = 0.0;
    let mut latencies = Vec::with_capacity(cases.len());
    for case in cases {
        let top: Vec<&String> = case.ranked_document_ids.iter().take(k).collect();
        let hits = case
            .relevant_document_ids
            .iter()
            .filter(|id| top.contains(id))
            .count();
        if !case.relevant_document_ids.is_empty() {
            recall_sum += hits as f64 / case.relevant_document_ids.len() as f64;
        }
        let rank = case
            .ranked_document_ids
            .iter()
            .position(|id| case.relevant_document_ids.contains(id))
            .map(|index| index + 1);
        if let Some(rank) = rank {
            mrr_sum += 1.0 / rank as f64;
        }
        latencies.push(case.latency_ms);
    }
    latencies.sort_unstable();
    let p95_index = ((latencies.len() as f64 * 0.95).ceil() as usize)
        .saturating_sub(1)
        .min(latencies.len() - 1);

    EvalReport {
        cases: cases.len(),
        recall_at_k: recall_sum / cases.len() as f64,
        mrr: mrr_sum / cases.len() as f64,
        p95_latency_ms: latencies[p95_index],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metrics_match_a_small_benchmark_set() {
        let cases = vec![
            EvalCase {
                query: "q1".to_owned(),
                relevant_document_ids: vec!["a".to_owned()],
                ranked_document_ids: vec!["a".to_owned(), "b".to_owned()],
                latency_ms: 10,
            },
            EvalCase {
                query: "q2".to_owned(),
                relevant_document_ids: vec!["b".to_owned()],
                ranked_document_ids: vec!["c".to_owned(), "b".to_owned()],
                latency_ms: 30,
            },
        ];
        let report = evaluate(&cases, 1);
        assert_eq!(report.cases, 2);
        assert_eq!(report.recall_at_k, 0.5);
        assert!((report.mrr - 0.75).abs() < 1e-9);
        assert_eq!(report.p95_latency_ms, 30);
    }
}
