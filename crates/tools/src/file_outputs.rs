use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use lanting_computerd::ops::FsBytes;
use lanting_provider::ToolSpec;
use lanting_store::user_files;
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::{
    ApprovalPolicy, Tool, ToolContext, ToolError, ToolFileOutput, ToolOutput, computerd_client,
};

const MAX_FILE_NAME_CHARS: usize = 200;
const MAX_TEXT_FILE_BYTES: usize = 2 * 1024 * 1024;
const MAX_IMAGE_FILE_BYTES: usize = 8 * 1024 * 1024;
const MAX_DOCUMENT_FILE_BYTES: usize = 8 * 1024 * 1024;

#[derive(Clone)]
pub struct FilePublishTool {
    store: lanting_store::Store,
    object_store: lanting_knowledge::S3Store,
    computerd_url_template: String,
    client: reqwest::Client,
}

impl FilePublishTool {
    pub fn new(
        store: lanting_store::Store,
        object_store: lanting_knowledge::S3Store,
        computerd_url_template: impl Into<String>,
    ) -> Self {
        Self {
            store,
            object_store,
            computerd_url_template: computerd_url_template.into(),
            client: computerd_client(),
        }
    }
}

#[derive(Debug, Deserialize)]
struct PublishFileArgs {
    path: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    mime: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FileRule {
    kind: &'static str,
    max_bytes: usize,
}

#[async_trait]
impl Tool for FilePublishTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "publish_file".to_owned(),
            description: "Publish a generated file from the attached computer workspace to the current user's personal file library".to_owned(),
            schema: json!({
                "type": "object",
                "properties": {
                    "path": {
                        "type": "string",
                        "description": "Path of the generated file in the attached cloud computer workspace"
                    },
                    "name": {
                        "type": "string",
                        "description": "Optional file name to show in the personal file library"
                    },
                    "mime": {
                        "type": "string",
                        "description": "Optional MIME type; inferred from the file path when omitted"
                    }
                },
                "required": ["path"]
            }),
        }
    }

    fn approval(&self) -> ApprovalPolicy {
        ApprovalPolicy::Auto
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<ToolOutput, ToolError> {
        let parsed: PublishFileArgs = serde_json::from_value(args)
            .map_err(|err| ToolError::InvalidArguments(err.to_string()))?;
        let path = parsed.path.trim();
        if path.is_empty() {
            return Err(ToolError::InvalidArguments(
                "path must not be empty".to_owned(),
            ));
        }

        let raw_name = match parsed.name.as_deref() {
            Some(name) => name,
            None => basename(path),
        };
        let name = sanitize_file_name(raw_name)
            .ok_or_else(|| ToolError::InvalidArguments("file name must not be empty".to_owned()))?;
        let mime = resolve_mime(path, parsed.mime.as_deref()).ok_or_else(|| {
            ToolError::InvalidArguments(
                "unsupported file type; provide a supported MIME type or file extension".to_owned(),
            )
        })?;

        let user_id = ctx.user_id.ok_or_else(|| {
            ToolError::InvalidArguments("publish_file requires an authenticated user".to_owned())
        })?;
        let computer_id = ctx.computer_id.ok_or(ToolError::NoComputer)?;
        let base = self
            .computerd_url_template
            .replace("{computer_id}", &computer_id.to_string());
        let fs_bytes = self
            .client
            .get(format!("{}/fs/read-bytes", base.trim_end_matches('/')))
            .query(&[("path", path)])
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
            .map_err(|err| ToolError::Daemon(err.to_string()))?
            .json::<FsBytes>()
            .await
            .map_err(|err| ToolError::Daemon(err.to_string()))?;
        let bytes = STANDARD
            .decode(fs_bytes.data_base64.trim())
            .map_err(|err| ToolError::Daemon(format!("invalid file data from computer: {err}")))?;
        let rule = validate_file_bytes(&mime, &bytes)?;
        let byte_size = i64::try_from(bytes.len())
            .map_err(|_| ToolError::Daemon("file size does not fit in i64".to_owned()))?;

        let object_key = format!(
            "{}/{}/library/{}/{}",
            ctx.tenant_id,
            ctx.space_id,
            user_id,
            Uuid::new_v4()
        );
        self.object_store
            .put(&object_key, &mime, &bytes)
            .await
            .map_err(|err| ToolError::Daemon(format!("object store error: {err}")))?;

        let mut tx = match self.store.begin_tenant(ctx.tenant_id).await {
            Ok(tx) => tx,
            Err(err) => {
                let _ = self.object_store.delete(&object_key).await;
                return Err(ToolError::Daemon(err.to_string()));
            }
        };
        let row = match user_files::create(
            &mut tx,
            user_files::NewUserFile {
                space_id: ctx.space_id,
                user_id,
                name: &name,
                mime: &mime,
                kind: rule.kind,
                byte_size,
                object_key: &object_key,
            },
        )
        .await
        {
            Ok(row) => row,
            Err(err) => {
                let _ = self.object_store.delete(&object_key).await;
                return Err(ToolError::Daemon(err.to_string()));
            }
        };
        if let Err(err) = tx.commit().await {
            let _ = self.object_store.delete(&object_key).await;
            return Err(ToolError::Daemon(err.to_string()));
        }

        let id = row.id;
        let file_url = format!("/files/{id}");
        let download_path = format!("/files/{id}/content");
        Ok(ToolOutput {
            content: format!("file_id={id}\ndownload_path={download_path}"),
            is_error: false,
            image_urls: Vec::new(),
            video_urls: Vec::new(),
            file_outputs: vec![ToolFileOutput {
                name,
                mime,
                url: file_url,
            }],
        })
    }
}

fn resolve_mime(path: &str, requested: Option<&str>) -> Option<String> {
    if let Some(requested) = requested.map(str::trim).filter(|value| !value.is_empty()) {
        let normalized = normalize_mime(requested);
        return file_rule(&normalized).map(|_| normalized);
    }
    infer_mime(path).map(str::to_owned)
}

fn normalize_mime(value: &str) -> String {
    let normalized = value
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    match normalized.as_str() {
        "application/csv" | "text/x-csv" => "text/csv".to_owned(),
        "text/tsv" => "text/tab-separated-values".to_owned(),
        "application/x-json" | "text/json" => "application/json".to_owned(),
        "text/x-markdown" => "text/markdown".to_owned(),
        "image/jpg" | "image/pjpeg" => "image/jpeg".to_owned(),
        "application/x-zip" | "application/x-zip-compressed" => "application/zip".to_owned(),
        _ => normalized,
    }
}

fn infer_mime(path: &str) -> Option<&'static str> {
    let extension = basename(path).rsplit_once('.')?.1.to_ascii_lowercase();
    match extension.as_str() {
        "csv" => Some("text/csv"),
        "tsv" => Some("text/tab-separated-values"),
        "json" => Some("application/json"),
        "md" => Some("text/markdown"),
        "txt" => Some("text/plain"),
        "xlsx" => Some("application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"),
        "pdf" => Some("application/pdf"),
        "docx" => Some("application/vnd.openxmlformats-officedocument.wordprocessingml.document"),
        "pptx" => Some("application/vnd.openxmlformats-officedocument.presentationml.presentation"),
        "zip" => Some("application/zip"),
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "webp" => Some("image/webp"),
        "gif" => Some("image/gif"),
        _ => None,
    }
}

fn basename(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

fn sanitize_file_name(raw: &str) -> Option<String> {
    let sanitized = raw
        .trim()
        .chars()
        .map(|character| {
            if character.is_control() || matches!(character, '/' | '\\') {
                '_'
            } else {
                character
            }
        })
        .collect::<String>();
    let sanitized = sanitized.trim();
    if sanitized.is_empty() {
        return None;
    }
    Some(truncate_file_name(sanitized, MAX_FILE_NAME_CHARS))
}

fn truncate_file_name(name: &str, max_chars: usize) -> String {
    if name.chars().count() <= max_chars {
        return name.to_owned();
    }
    if let Some((stem, extension)) = name.rsplit_once('.') {
        let extension_chars = extension.chars().count();
        if !stem.is_empty() && extension_chars > 0 && extension_chars.saturating_add(1) < max_chars
        {
            let stem_limit = max_chars - extension_chars - 1;
            let mut truncated = stem.chars().take(stem_limit).collect::<String>();
            truncated.push('.');
            truncated.push_str(extension);
            return truncated;
        }
    }
    name.chars().take(max_chars).collect()
}

fn file_rule(mime: &str) -> Option<FileRule> {
    match mime {
        "text/csv"
        | "text/tab-separated-values"
        | "application/json"
        | "text/markdown"
        | "text/plain" => Some(FileRule {
            kind: "text",
            max_bytes: MAX_TEXT_FILE_BYTES,
        }),
        "image/png" | "image/jpeg" | "image/webp" | "image/gif" => Some(FileRule {
            kind: "image",
            max_bytes: MAX_IMAGE_FILE_BYTES,
        }),
        "application/pdf"
        | "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
        | "application/vnd.openxmlformats-officedocument.presentationml.presentation"
        | "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
        | "application/zip" => Some(FileRule {
            kind: "document",
            max_bytes: MAX_DOCUMENT_FILE_BYTES,
        }),
        _ => None,
    }
}

fn validate_file_bytes(mime: &str, bytes: &[u8]) -> Result<FileRule, ToolError> {
    let rule = file_rule(mime).ok_or_else(|| {
        ToolError::InvalidArguments(format!("unsupported file MIME type {mime:?}"))
    })?;
    if bytes.is_empty() {
        return Err(ToolError::InvalidArguments(
            "file must not be empty".to_owned(),
        ));
    }
    if bytes.len() > rule.max_bytes {
        return Err(ToolError::InvalidArguments(format!(
            "{} file exceeds {} bytes",
            rule.kind, rule.max_bytes
        )));
    }
    Ok(rule)
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    use axum::extract::{Query, State};
    use axum::http::{Method, StatusCode, Uri};
    use axum::routing::get;
    use axum::{Json, Router};
    use lanting_store::{ComputerId, Store, spaces, tenants, user_files, users};
    use lanting_types::{RunId, SessionId, TenantId, UserId};

    use super::*;

    type FakeObjects = Arc<Mutex<HashMap<String, Vec<u8>>>>;

    #[test]
    fn infers_supported_mime_types_from_extensions() {
        let cases = [
            ("data.csv", "text/csv"),
            ("data.tsv", "text/tab-separated-values"),
            ("data.json", "application/json"),
            ("README.MD", "text/markdown"),
            ("notes.txt", "text/plain"),
            (
                "sheet.xlsx",
                "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
            ),
            ("report.pdf", "application/pdf"),
            (
                "report.docx",
                "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
            ),
            (
                "slides.pptx",
                "application/vnd.openxmlformats-officedocument.presentationml.presentation",
            ),
            ("bundle.zip", "application/zip"),
            ("image.png", "image/png"),
            ("image.jpg", "image/jpeg"),
            ("image.jpeg", "image/jpeg"),
            ("image.webp", "image/webp"),
            ("image.gif", "image/gif"),
        ];
        for (path, expected) in cases {
            assert_eq!(infer_mime(path), Some(expected), "{path}");
        }
        assert_eq!(infer_mime("unknown.bin"), None);
    }

    #[test]
    fn normalizes_and_canonicalizes_requested_mime_types() {
        assert_eq!(normalize_mime(" Text/CSV ; charset=utf-8"), "text/csv");
        assert_eq!(normalize_mime("IMAGE/JPG"), "image/jpeg");
        assert_eq!(
            normalize_mime("application/x-zip-compressed"),
            "application/zip"
        );
        assert_eq!(
            resolve_mime("file.csv", Some("text/csv; charset=utf-8")).as_deref(),
            Some("text/csv")
        );
        assert_eq!(
            resolve_mime("file.unknown", Some("image/jpg")).as_deref(),
            Some("image/jpeg")
        );
        assert_eq!(
            resolve_mime("file.unknown", Some("application/octet-stream")),
            None
        );
    }

    #[test]
    fn uses_safe_basename_or_supplied_name_and_removes_unsafe_characters() {
        assert_eq!(
            sanitize_file_name(basename("/workspace/out/report.pdf")).as_deref(),
            Some("report.pdf")
        );
        assert_eq!(
            sanitize_file_name(basename(r"C:\workspace\out\report.pdf")).as_deref(),
            Some("report.pdf")
        );
        assert_eq!(
            sanitize_file_name("../bad\r\n/name\\file.txt").as_deref(),
            Some(".._bad___name_file.txt")
        );
        assert_eq!(sanitize_file_name(" \n\t "), None);
    }

    #[test]
    fn truncates_file_names_to_two_hundred_characters_and_preserves_extension() {
        let raw = format!("{}.csv", "a".repeat(250));
        let sanitized = sanitize_file_name(&raw).expect("sanitized name");
        assert_eq!(sanitized.chars().count(), MAX_FILE_NAME_CHARS);
        assert!(sanitized.ends_with(".csv"));
        assert_eq!(sanitized.matches('a').count(), MAX_FILE_NAME_CHARS - 4);
    }

    #[test]
    fn maps_supported_mime_types_to_library_kinds_and_limits() {
        for mime in [
            "text/csv",
            "text/tab-separated-values",
            "application/json",
            "text/markdown",
            "text/plain",
        ] {
            assert_eq!(
                file_rule(mime),
                Some(FileRule {
                    kind: "text",
                    max_bytes: MAX_TEXT_FILE_BYTES,
                }),
                "{mime}"
            );
        }
        for mime in ["image/png", "image/jpeg", "image/webp", "image/gif"] {
            assert_eq!(
                file_rule(mime),
                Some(FileRule {
                    kind: "image",
                    max_bytes: MAX_IMAGE_FILE_BYTES,
                }),
                "{mime}"
            );
        }
        for mime in [
            "application/pdf",
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
            "application/vnd.openxmlformats-officedocument.presentationml.presentation",
            "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
            "application/zip",
        ] {
            assert_eq!(
                file_rule(mime),
                Some(FileRule {
                    kind: "document",
                    max_bytes: MAX_DOCUMENT_FILE_BYTES,
                }),
                "{mime}"
            );
        }
        assert_eq!(file_rule("application/octet-stream"), None);
    }

    #[test]
    fn rejects_empty_oversized_and_unsupported_files() {
        assert!(matches!(
            validate_file_bytes("text/plain", &[]),
            Err(ToolError::InvalidArguments(_))
        ));
        assert!(matches!(
            validate_file_bytes("application/octet-stream", b"x"),
            Err(ToolError::InvalidArguments(_))
        ));

        for (mime, limit) in [
            ("text/plain", MAX_TEXT_FILE_BYTES),
            ("image/png", MAX_IMAGE_FILE_BYTES),
            ("application/zip", MAX_DOCUMENT_FILE_BYTES),
        ] {
            let at_limit = vec![0; limit];
            assert!(validate_file_bytes(mime, &at_limit).is_ok(), "{mime}");
            let over_limit = vec![0; limit + 1];
            assert!(
                matches!(
                    validate_file_bytes(mime, &over_limit),
                    Err(ToolError::InvalidArguments(_))
                ),
                "{mime}"
            );
        }
    }

    async fn fake_s3(
        State(objects): State<FakeObjects>,
        method: Method,
        uri: Uri,
        body: axum::body::Bytes,
    ) -> (StatusCode, Vec<u8>) {
        let key = uri.path().trim_start_matches("/lanting/").to_owned();
        match method {
            Method::PUT => {
                objects.lock().unwrap().insert(key, body.to_vec());
                (StatusCode::OK, Vec::new())
            }
            Method::GET => match objects.lock().unwrap().get(&key).cloned() {
                Some(bytes) => (StatusCode::OK, bytes),
                None => (StatusCode::NOT_FOUND, Vec::new()),
            },
            Method::DELETE => {
                objects.lock().unwrap().remove(&key);
                (StatusCode::NO_CONTENT, Vec::new())
            }
            _ => (StatusCode::METHOD_NOT_ALLOWED, Vec::new()),
        }
    }

    async fn fake_file_bytes(Query(query): Query<HashMap<String, String>>) -> Json<FsBytes> {
        assert_eq!(
            query.get("path").map(String::as_str),
            Some("output/report.csv")
        );
        let bytes = b"name,total\nalpha,42\n";
        Json(FsBytes {
            path: "output/report.csv".to_owned(),
            data_base64: STANDARD.encode(bytes),
            size: bytes.len(),
        })
    }

    #[tokio::test]
    async fn publishes_binary_workspace_file_to_library_and_object_store() {
        let Some(url) = std::env::var("LANTING_TEST_DATABASE_URL")
            .ok()
            .filter(|value| !value.trim().is_empty())
        else {
            println!("skipping: set LANTING_TEST_DATABASE_URL to run publish_file test");
            return;
        };
        let store = Store::connect(&url).await.expect("connect test database");
        if let Err(err) = store.migrate().await {
            println!("note: test database was already migrated: {err}");
        }

        let tenant = TenantId::new(Uuid::new_v4());
        let mut tx = store.begin_tenant(tenant).await.expect("begin tenant");
        tenants::create(&mut tx, &format!("publish-{tenant}"), "Publish Test")
            .await
            .expect("create tenant");
        let space = spaces::create(&mut tx, "General")
            .await
            .expect("create space");
        let user = users::upsert_by_email(
            &mut tx,
            &format!("publish-{}@example.invalid", Uuid::new_v4()),
            "Publisher",
        )
        .await
        .expect("create user");
        tx.commit().await.expect("commit fixture");

        let objects = Arc::new(Mutex::new(HashMap::new()));
        let s3_listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind fake s3");
        let s3_address = s3_listener.local_addr().expect("fake s3 address");
        let s3_app = Router::new().fallback(fake_s3).with_state(objects.clone());
        tokio::spawn(async move {
            let _ = axum::serve(s3_listener, s3_app).await;
        });

        let computer_listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind fake computerd");
        let computer_address = computer_listener
            .local_addr()
            .expect("fake computerd address");
        let computer_app = Router::new().route("/fs/read-bytes", get(fake_file_bytes));
        tokio::spawn(async move {
            let _ = axum::serve(computer_listener, computer_app).await;
        });

        let object_store = lanting_knowledge::S3Store::new(
            format!("http://{s3_address}"),
            "lanting",
            "us-east-1",
            "test-access",
            "test-secret",
        );
        let tool = FilePublishTool::new(
            store.clone(),
            object_store,
            format!("http://{computer_address}"),
        );
        let context = ToolContext {
            tenant_id: tenant,
            space_id: space.id,
            session_id: SessionId::new(Uuid::new_v4()),
            run_id: RunId::new(Uuid::new_v4()),
            user_id: Some(UserId::new(user.id.into_inner())),
            agent_id: None,
            computer_id: Some(ComputerId::new(Uuid::new_v4())),
            workspace_root: None,
            permission_mode: "request".to_owned(),
        };
        let output = tool
            .execute(&context, json!({"path": "output/report.csv"}))
            .await
            .expect("publish file");
        assert!(!output.is_error);
        assert_eq!(output.file_outputs.len(), 1);
        assert_eq!(output.file_outputs[0].name, "report.csv");
        assert_eq!(output.file_outputs[0].mime, "text/csv");
        assert!(output.file_outputs[0].url.starts_with("/files/"));
        assert_eq!(objects.lock().unwrap().len(), 1);

        let mut tx = store.begin_tenant(tenant).await.expect("begin inspect");
        let files = user_files::list(&mut tx, space.id, context.user_id.unwrap(), None, 50, 0)
            .await
            .expect("list library");
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].name, "report.csv");
        assert_eq!(files[0].kind, "text");
        assert_eq!(files[0].byte_size, 20);
        tx.commit().await.expect("commit inspect");
    }
}
