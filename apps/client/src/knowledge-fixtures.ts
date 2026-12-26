/**
 * Real M2 knowledge payloads, mirroring the shapes `crates/gateway/src/state.rs`
 * serialises and the responses pinned by `crates/gateway/src/tests.rs`:
 * `CollectionView`, `DocumentView`, `SearchHitView` and the 400 error bodies
 * the client maps to UI states (`empty_name`, `unsupported_mime`,
 * `empty_content`, `empty_query`).
 *
 * All ids are the zero UUID with a distinct suffix so nothing here points at
 * a real tenant, device or person.
 */
import type { Collection, Document, SearchHit } from "./api";

export const COLLECTION_ID = "00000000-0000-0000-0000-0000000000d1";
export const COLLECTION_ID_SECOND = "00000000-0000-0000-0000-0000000000d2";

export const DOCUMENT_ID = "00000000-0000-0000-0000-0000000000e1";
export const DOCUMENT_ID_READY = "00000000-0000-0000-0000-0000000000e2";
export const DOCUMENT_ID_FAILED = "00000000-0000-0000-0000-0000000000e3";

export const CHUNK_ID = "00000000-0000-0000-0000-0000000000f1";
export const CHUNK_ID_SECOND = "00000000-0000-0000-0000-0000000000f2";

const CREATED_AT = "2023-11-14T22:13:20Z";

export const COLLECTION_HANDBOOK: Collection = {
  id: COLLECTION_ID,
  name: "Handbook",
  created_at: CREATED_AT,
};

export const COLLECTION_RUNBOOKS: Collection = {
  id: COLLECTION_ID_SECOND,
  name: "Runbooks",
  created_at: CREATED_AT,
};

/** A freshly uploaded document, as `POST /documents` returns it. */
export const DOCUMENT_PENDING: Document = {
  id: DOCUMENT_ID,
  collection_id: COLLECTION_ID,
  name: "handbook.md",
  mime: "text/markdown",
  byte_size: 17,
  status: "pending",
  error: null,
  created_at: CREATED_AT,
};

export const DOCUMENT_READY: Document = {
  id: DOCUMENT_ID_READY,
  collection_id: COLLECTION_ID,
  name: "runbook.txt",
  mime: "text/plain",
  byte_size: 2048,
  status: "ready",
  error: null,
  created_at: CREATED_AT,
};

export const DOCUMENT_FAILED: Document = {
  id: DOCUMENT_ID_FAILED,
  collection_id: null,
  name: "broken.html",
  mime: "text/html",
  byte_size: 64,
  status: "failed",
  error: "embedding failed: provider returned 500",
  created_at: CREATED_AT,
};

/** The hit `crates/gateway/src/tests.rs` pins for `GET /knowledge/search`. */
export const SEARCH_HIT_HANDBOOK: SearchHit = {
  chunk_id: CHUNK_ID,
  document_id: DOCUMENT_ID,
  document_name: "handbook.md",
  content: "lanting keeps run events in postgres",
  page: 2,
  char_offset: 128,
  score: 0.5,
};

/** A hit without a page number and a score that needs rounding. */
export const SEARCH_HIT_RUNBOOK: SearchHit = {
  chunk_id: CHUNK_ID_SECOND,
  document_id: DOCUMENT_ID_READY,
  document_name: "runbook.txt",
  content: "restart the worker with the queue drained",
  page: null,
  char_offset: 0,
  score: 0.3333333333333333,
};

export const SEARCH_HITS: SearchHit[] = [SEARCH_HIT_HANDBOOK, SEARCH_HIT_RUNBOOK];

/** `ApiError::bad_request("unsupported_mime", ..)` from `POST /documents`. */
export const UNSUPPORTED_MIME_BODY = {
  code: "unsupported_mime",
  message: "mime type must be one of text/plain, text/markdown, text/html",
};

/** `ApiError::bad_request("empty_query", ..)` from `GET /knowledge/search`. */
export const EMPTY_QUERY_BODY = {
  code: "empty_query",
  message: "search query must not be empty",
};
