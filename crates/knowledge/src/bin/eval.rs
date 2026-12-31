//! Runs the retrieval evaluation set against a live tenant database.
//!
//! Required environment:
//!   LANTING_DATABASE_URL, LANTING_EVAL_TENANT_ID, LANTING_EVAL_SPACE_ID
//! Optional:
//!   LANTING_EVAL_CASES, LANTING_EVAL_COLLECTION_ID, LANTING_EVAL_TOP_K

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Instant;

use lanting_knowledge::{EvalCase, evaluate, hybrid_search};
use lanting_model_resolver::ModelResolver;
use lanting_provider::{EmbedRequest, ModelRole};
use lanting_store::crypto::Cipher;
use lanting_store::{CollectionId, Store};
use lanting_types::{SpaceId, TenantId};
use serde::Deserialize;

#[derive(Debug, Deserialize)]
struct QueryCase {
    query: String,
    relevant_document_ids: Vec<String>,
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    match run().await {
        Ok(report) => {
            println!(
                "{}",
                serde_json::to_string_pretty(&report).unwrap_or_else(|_| "{}".to_owned())
            );
            ExitCode::SUCCESS
        }
        Err(message) => {
            eprintln!("knowledge eval: {message}");
            ExitCode::from(1)
        }
    }
}

async fn run() -> Result<lanting_knowledge::EvalReport, String> {
    let database_url =
        std::env::var("LANTING_DATABASE_URL").map_err(|_| "LANTING_DATABASE_URL is unset")?;
    let tenant_id: TenantId = env_uuid("LANTING_EVAL_TENANT_ID")?
        .parse()
        .map_err(|err| format!("LANTING_EVAL_TENANT_ID is not a UUID: {err}"))?;
    let space_id: SpaceId = env_uuid("LANTING_EVAL_SPACE_ID")?
        .parse()
        .map_err(|err| format!("LANTING_EVAL_SPACE_ID is not a UUID: {err}"))?;
    let collection_id = std::env::var("LANTING_EVAL_COLLECTION_ID")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .map(|value| value.parse::<CollectionId>())
        .transpose()
        .map_err(|err| format!("LANTING_EVAL_COLLECTION_ID is not a UUID: {err}"))?;
    let cases_path = std::env::var("LANTING_EVAL_CASES")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            PathBuf::from(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/fixtures/eval_cases.json"
            ))
        });
    let raw = std::fs::read_to_string(&cases_path)
        .map_err(|err| format!("could not read {}: {err}", cases_path.display()))?;
    let queries: Vec<QueryCase> =
        serde_json::from_str(&raw).map_err(|err| format!("invalid eval fixture: {err}"))?;
    if queries.is_empty() {
        return Err("evaluation fixture has no cases".to_owned());
    }
    let top_k = std::env::var("LANTING_EVAL_TOP_K")
        .ok()
        .and_then(|value| value.parse::<i64>().ok())
        .unwrap_or(10);

    let store = Store::connect(&database_url)
        .await
        .map_err(|err| format!("database connection failed: {err}"))?;
    let cipher = Cipher::from_env().ok();
    let resolver = ModelResolver::new(store.clone(), cipher);

    let mut evaluated = Vec::with_capacity(queries.len());
    for case in queries {
        let embedding = match resolver
            .resolve_role(tenant_id, space_id, None, ModelRole::Embedding)
            .await
        {
            Ok(resolved) => resolved
                .provider
                .embed(EmbedRequest {
                    model: resolved.reference.model().to_owned(),
                    input: vec![case.query.clone()],
                })
                .await
                .ok(),
            Err(_) => None,
        };
        let embedding = match embedding {
            Some(mut vectors) => vectors
                .pop()
                .filter(|vector| vector.len() == lanting_knowledge::SCHEMA_EMBEDDING_DIM),
            None => None,
        };
        let started = Instant::now();
        let mut tx = store
            .begin_tenant(tenant_id)
            .await
            .map_err(|err| format!("tenant transaction failed: {err}"))?;
        let hits = hybrid_search(
            &mut tx,
            space_id,
            &case.query,
            embedding.as_deref(),
            collection_id,
            None,
            top_k,
        )
        .await
        .map_err(|err| format!("retrieval failed: {err}"))?;
        tx.commit()
            .await
            .map_err(|err| format!("commit failed: {err}"))?;
        let latency_ms = started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
        let ranked_document_ids = hits
            .into_iter()
            .map(|hit| hit.document_id.to_string())
            .collect();
        evaluated.push(EvalCase {
            query: case.query,
            relevant_document_ids: case.relevant_document_ids,
            ranked_document_ids,
            latency_ms,
        });
    }
    Ok(evaluate(&evaluated, top_k.max(1) as usize))
}

fn env_uuid(name: &str) -> Result<String, String> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| format!("{name} is unset"))
}
