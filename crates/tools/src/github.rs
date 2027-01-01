//! Repository-aware GitHub tools for coding Agents.

use std::time::Duration;

use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use lanting_provider::ToolSpec;
use reqwest::Method;
use serde_json::{Value, json};
use url::Url;

use crate::{ApprovalPolicy, Tool, ToolContext, ToolError, ToolOutput};

/// Default GitHub REST API base URL.
pub const DEFAULT_GITHUB_API_URL: &str = "https://api.github.com";
/// Environment variable overriding the GitHub REST API base URL.
pub const ENV_GITHUB_API_URL: &str = "LANTING_GITHUB_API_URL";

const MAX_RESPONSE_BYTES: usize = 2 * 1024 * 1024;
const MAX_TOOL_TEXT_CHARS: usize = 64_000;
const MAX_FILE_CONTENT_CHARS: usize = 50_000;

#[derive(Clone)]
pub(crate) struct GitHubApi {
    client: reqwest::Client,
    base_url: String,
    token: String,
}

impl GitHubApi {
    pub(crate) fn new(token: impl Into<String>, base_url: impl Into<String>) -> Self {
        Self {
            client: reqwest::Client::builder()
                .timeout(Duration::from_secs(30))
                .build()
                .unwrap_or_else(|_| reqwest::Client::new()),
            base_url: base_url.into().trim().trim_end_matches('/').to_owned(),
            token: token.into(),
        }
    }

    fn url(&self, segments: &[&str], query: &[(&str, String)]) -> Result<Url, ToolError> {
        let mut url = Url::parse(&self.base_url).map_err(|_| {
            ToolError::InvalidArguments("GitHub API base URL is invalid".to_owned())
        })?;
        if !matches!(url.scheme(), "http" | "https")
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return Err(ToolError::InvalidArguments(
                "GitHub API base URL must be http(s) without credentials".to_owned(),
            ));
        }
        {
            let mut path = url.path_segments_mut().map_err(|_| {
                ToolError::InvalidArguments("GitHub API base URL cannot be a base".to_owned())
            })?;
            path.pop_if_empty().extend(segments);
        }
        if !query.is_empty() {
            url.query_pairs_mut()
                .extend_pairs(query.iter().map(|(key, value)| (*key, value)));
        }
        Ok(url)
    }

    async fn send(
        &self,
        method: Method,
        segments: &[&str],
        query: &[(&str, String)],
        body: Option<Value>,
    ) -> Result<Value, ToolError> {
        let url = self.url(segments, query)?;
        let mut request = self
            .client
            .request(method, url)
            .bearer_auth(&self.token)
            .header(reqwest::header::ACCEPT, "application/vnd.github+json")
            .header(reqwest::header::USER_AGENT, "lanting-agent")
            .header("x-github-api-version", "2022-11-28");
        if let Some(body) = body {
            request = request.json(&body);
        }
        let response = request
            .send()
            .await
            .map_err(|err| ToolError::Daemon(format!("GitHub request failed: {err}")))?;
        let status = response.status();
        let bytes = response
            .bytes()
            .await
            .map_err(|err| ToolError::Daemon(format!("GitHub response failed: {err}")))?;
        if bytes.len() > MAX_RESPONSE_BYTES {
            return Err(ToolError::Daemon(
                "GitHub response exceeded the 2 MiB tool limit".to_owned(),
            ));
        }
        if !status.is_success() {
            let detail = String::from_utf8_lossy(&bytes);
            let detail = detail.chars().take(500).collect::<String>();
            return Err(ToolError::Daemon(format!("GitHub API {status}: {detail}")));
        }
        if bytes.is_empty() {
            return Ok(json!({}));
        }
        serde_json::from_slice(&bytes)
            .or_else(|_| Ok(json!({"text": String::from_utf8_lossy(&bytes).into_owned()})))
    }
}

/// Read-only GitHub repository, issue, pull request and file access.
pub struct GitHubReadTool {
    api: GitHubApi,
}

impl GitHubReadTool {
    pub(crate) fn new(api: GitHubApi) -> Self {
        Self { api }
    }
}

/// Approval-gated GitHub branch, file, pull request and comment mutations.
pub struct GitHubWriteTool {
    api: GitHubApi,
}

impl GitHubWriteTool {
    pub(crate) fn new(api: GitHubApi) -> Self {
        Self { api }
    }
}

fn output(value: Value) -> ToolOutput {
    ToolOutput {
        content: truncate(&value.to_string()),
        is_error: false,
        image_urls: Vec::new(),
        video_urls: Vec::new(),
        file_outputs: Vec::new(),
    }
}

fn truncate(value: &str) -> String {
    truncate_with_limit(value, MAX_TOOL_TEXT_CHARS).0
}

fn truncate_with_limit(value: &str, limit: usize) -> (String, bool) {
    if value.chars().count() <= limit {
        return (value.to_owned(), false);
    }
    let mut truncated = value.chars().take(limit).collect::<String>();
    truncated.push_str("\n[truncated]");
    (truncated, true)
}

fn required_string<'a>(args: &'a Value, key: &str) -> Result<&'a str, ToolError> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| ToolError::InvalidArguments(format!("{key} is required")))
}

fn optional_string<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

fn repository(args: &Value) -> Result<(String, String), ToolError> {
    let owner = validate_name(required_string(args, "owner")?, "owner")?;
    let repo = validate_name(required_string(args, "repo")?, "repo")?;
    Ok((owner, repo))
}

fn validate_name(value: &str, field: &str) -> Result<String, ToolError> {
    if value.is_empty()
        || value.chars().count() > 100
        || matches!(value, "." | "..")
        || !value
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.'))
    {
        return Err(ToolError::InvalidArguments(format!(
            "{field} is not a valid GitHub repository identifier"
        )));
    }
    Ok(value.to_owned())
}

fn validate_relative_path(value: &str) -> Result<Vec<String>, ToolError> {
    let trimmed = value.trim();
    if trimmed.starts_with('/') || trimmed.is_empty() || trimmed.chars().count() > 1024 {
        return Err(ToolError::InvalidArguments(
            "path must be a non-empty relative repository path".to_owned(),
        ));
    }
    let segments = trimmed
        .split('/')
        .map(|segment| {
            if segment.is_empty() || matches!(segment, "." | "..") || segment.contains('\0') {
                Err(ToolError::InvalidArguments(
                    "path contains an invalid segment".to_owned(),
                ))
            } else {
                Ok(segment.to_owned())
            }
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(segments)
}

fn validate_branch(value: &str, field: &str) -> Result<String, ToolError> {
    if value.is_empty()
        || value.chars().count() > 255
        || value.starts_with('/')
        || value.ends_with('/')
        || value.contains("..")
        || value.chars().any(|ch| {
            ch.is_control() || matches!(ch, ' ' | '~' | '^' | ':' | '?' | '*' | '[' | '\\')
        })
    {
        return Err(ToolError::InvalidArguments(format!(
            "{field} is not a valid Git branch name"
        )));
    }
    Ok(value.to_owned())
}

fn commit_files(args: &Value) -> Result<Vec<(String, String)>, ToolError> {
    let files = args
        .get("files")
        .and_then(Value::as_array)
        .filter(|files| !files.is_empty() && files.len() <= 50)
        .ok_or_else(|| {
            ToolError::InvalidArguments("files must contain between 1 and 50 entries".to_owned())
        })?;
    let mut total_bytes = 0usize;
    let mut paths = std::collections::HashSet::new();
    let mut parsed = Vec::with_capacity(files.len());
    for file in files {
        let path = validate_relative_path(
            file.get("path")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| {
                    ToolError::InvalidArguments("each file requires a path".to_owned())
                })?,
        )?
        .join("/");
        if !paths.insert(path.clone()) {
            return Err(ToolError::InvalidArguments(format!(
                "duplicate file path {path}"
            )));
        }
        let content = file.get("content").and_then(Value::as_str).ok_or_else(|| {
            ToolError::InvalidArguments(format!("file {path} requires string content"))
        })?;
        total_bytes = total_bytes.saturating_add(content.len());
        if content.len() > 5 * 1024 * 1024 || total_bytes > 10 * 1024 * 1024 {
            return Err(ToolError::InvalidArguments(
                "commit files exceed the GitHub 5 MiB per-file or 10 MiB total limit".to_owned(),
            ));
        }
        parsed.push((path, content.to_owned()));
    }
    Ok(parsed)
}

fn query_per_page(args: &Value) -> String {
    args.get("per_page")
        .and_then(Value::as_u64)
        .unwrap_or(30)
        .clamp(1, 100)
        .to_string()
}

fn query_page(args: &Value) -> String {
    args.get("page")
        .and_then(Value::as_u64)
        .unwrap_or(1)
        .clamp(1, 10_000)
        .to_string()
}

fn summary_repository(item: &Value) -> Value {
    json!({
        "full_name": item.get("full_name"),
        "private": item.get("private"),
        "description": item.get("description"),
        "default_branch": item.get("default_branch"),
        "html_url": item.get("html_url"),
        "updated_at": item.get("updated_at"),
    })
}

fn summary_issue(item: &Value) -> Value {
    json!({
        "number": item.get("number"),
        "title": item.get("title"),
        "state": item.get("state"),
        "user": item.pointer("/user/login"),
        "labels": item.get("labels").and_then(Value::as_array).map(|labels| {
            labels
                .iter()
                .filter_map(|label| label.get("name").and_then(Value::as_str))
                .collect::<Vec<_>>()
        }),
        "html_url": item.get("html_url"),
        "updated_at": item.get("updated_at"),
    })
}

fn summary_pull(item: &Value) -> Value {
    json!({
        "number": item.get("number"),
        "title": item.get("title"),
        "state": item.get("state"),
        "draft": item.get("draft"),
        "user": item.pointer("/user/login"),
        "head": item.pointer("/head/ref"),
        "base": item.pointer("/base/ref"),
        "html_url": item.get("html_url"),
        "updated_at": item.get("updated_at"),
    })
}

fn repo_segments<'a>(owner: &'a str, repo: &'a str) -> Vec<&'a str> {
    vec!["repos", owner, repo]
}

#[async_trait]
impl Tool for GitHubReadTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "github_read".to_owned(),
            description: "Inspect the connected GitHub account: list repositories, branches, issues and pull requests; read issue/PR details and repository files.".to_owned(),
            schema: json!({
                "type": "object",
                "properties": {
                    "action": {
                        "enum": [
                            "list_repositories", "search_repositories", "get_repository", "list_issues", "get_issue",
                            "list_pull_requests", "get_pull_request", "list_branches", "read_file"
                        ]
                    },
                    "owner": {"type": "string"},
                    "repo": {"type": "string"},
                    "number": {"type": "integer", "minimum": 1},
                    "path": {"type": "string"},
                    "ref": {"type": "string"},
                    "state": {"type": "string"},
                    "visibility": {"type": "string"},
                    "query": {"type": "string"},
                    "page": {"type": "integer", "minimum": 1, "maximum": 10000},
                    "per_page": {"type": "integer", "minimum": 1, "maximum": 100}
                },
                "required": ["action"]
            }),
        }
    }

    fn approval(&self) -> ApprovalPolicy {
        ApprovalPolicy::Auto
    }

    async fn execute(&self, _ctx: &ToolContext, args: Value) -> Result<ToolOutput, ToolError> {
        let action = required_string(&args, "action")?;
        match action {
            "list_repositories" => {
                let visibility = optional_string(&args, "visibility").unwrap_or("all");
                if !matches!(visibility, "all" | "public" | "private") {
                    return Err(ToolError::InvalidArguments(
                        "visibility must be all, public or private".to_owned(),
                    ));
                }
                let value = self
                    .api
                    .send(
                        Method::GET,
                        &["user", "repos"],
                        &[
                            ("sort", "updated".to_owned()),
                            ("per_page", query_per_page(&args)),
                            ("page", query_page(&args)),
                            ("visibility", visibility.to_owned()),
                        ],
                        None,
                    )
                    .await?;
                let repositories = value
                    .as_array()
                    .map(|items| items.iter().map(summary_repository).collect::<Vec<_>>())
                    .unwrap_or_default();
                Ok(output(json!({"repositories": repositories})))
            }
            "search_repositories" => {
                let query = required_string(&args, "query")?;
                if query.chars().count() > 256 {
                    return Err(ToolError::InvalidArguments(
                        "query must be at most 256 characters".to_owned(),
                    ));
                }
                let value = self
                    .api
                    .send(
                        Method::GET,
                        &["search", "repositories"],
                        &[
                            ("q", query.to_owned()),
                            ("per_page", query_per_page(&args)),
                            ("page", query_page(&args)),
                        ],
                        None,
                    )
                    .await?;
                let repositories = value
                    .get("items")
                    .and_then(Value::as_array)
                    .map(|items| items.iter().map(summary_repository).collect::<Vec<_>>())
                    .unwrap_or_default();
                Ok(output(json!({
                    "total_count": value.get("total_count"),
                    "repositories": repositories,
                })))
            }
            "get_repository" => {
                let (owner, repo) = repository(&args)?;
                let segments = repo_segments(&owner, &repo);
                let value = self.api.send(Method::GET, &segments, &[], None).await?;
                Ok(output(summary_repository(&value)))
            }
            "list_issues" => {
                let (owner, repo) = repository(&args)?;
                let state = optional_string(&args, "state").unwrap_or("open");
                if !matches!(state, "open" | "closed" | "all") {
                    return Err(ToolError::InvalidArguments(
                        "state must be open, closed or all".to_owned(),
                    ));
                }
                let mut segments = repo_segments(&owner, &repo);
                segments.push("issues");
                let value = self
                    .api
                    .send(
                        Method::GET,
                        &segments,
                        &[
                            ("state", state.to_owned()),
                            ("per_page", query_per_page(&args)),
                            ("page", query_page(&args)),
                        ],
                        None,
                    )
                    .await?;
                let issues = value
                    .as_array()
                    .map(|items| {
                        items
                            .iter()
                            .filter(|item| item.get("pull_request").is_none())
                            .map(summary_issue)
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default();
                Ok(output(json!({"issues": issues})))
            }
            "get_issue" => {
                let (owner, repo) = repository(&args)?;
                let number = args
                    .get("number")
                    .and_then(Value::as_u64)
                    .filter(|value| *value > 0)
                    .ok_or_else(|| {
                        ToolError::InvalidArguments("number must be a positive integer".to_owned())
                    })?;
                let mut segments = repo_segments(&owner, &repo);
                segments.push("issues");
                let number_segment = number.to_string();
                segments.push(&number_segment);
                let issue_value = self.api.send(Method::GET, &segments, &[], None).await?;
                segments.push("comments");
                let comments = self
                    .api
                    .send(
                        Method::GET,
                        &segments,
                        &[("per_page", "50".to_owned())],
                        None,
                    )
                    .await?;
                let comments = comments
                    .as_array()
                    .map(|items| {
                        items
                            .iter()
                            .map(|comment| {
                                json!({
                                    "user": comment.pointer("/user/login"),
                                    "body": comment.get("body").and_then(Value::as_str).map(truncate),
                                    "created_at": comment.get("created_at"),
                                    "html_url": comment.get("html_url"),
                                })
                            })
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default();
                let mut issue = summary_issue(&issue_value);
                if let Some(object) = issue.as_object_mut() {
                    object.insert(
                        "body".to_owned(),
                        issue_value.get("body").cloned().unwrap_or(Value::Null),
                    );
                }
                Ok(output(json!({"issue": issue, "comments": comments})))
            }
            "list_pull_requests" => {
                let (owner, repo) = repository(&args)?;
                let state = optional_string(&args, "state").unwrap_or("open");
                if !matches!(state, "open" | "closed" | "all") {
                    return Err(ToolError::InvalidArguments(
                        "state must be open, closed or all".to_owned(),
                    ));
                }
                let mut segments = repo_segments(&owner, &repo);
                segments.push("pulls");
                let value = self
                    .api
                    .send(
                        Method::GET,
                        &segments,
                        &[
                            ("state", state.to_owned()),
                            ("per_page", query_per_page(&args)),
                            ("page", query_page(&args)),
                        ],
                        None,
                    )
                    .await?;
                let pulls = value
                    .as_array()
                    .map(|items| items.iter().map(summary_pull).collect::<Vec<_>>())
                    .unwrap_or_default();
                Ok(output(json!({"pull_requests": pulls})))
            }
            "get_pull_request" => {
                let (owner, repo) = repository(&args)?;
                let number = args
                    .get("number")
                    .and_then(Value::as_u64)
                    .filter(|value| *value > 0)
                    .ok_or_else(|| {
                        ToolError::InvalidArguments("number must be a positive integer".to_owned())
                    })?;
                let mut segments = repo_segments(&owner, &repo);
                segments.push("pulls");
                let number_segment = number.to_string();
                segments.push(&number_segment);
                let pull = self.api.send(Method::GET, &segments, &[], None).await?;
                segments.push("files");
                let files = self
                    .api
                    .send(
                        Method::GET,
                        &segments,
                        &[("per_page", "50".to_owned())],
                        None,
                    )
                    .await?;
                let files = files
                    .as_array()
                    .map(|items| {
                        items
                            .iter()
                            .map(|file| {
                                json!({
                                    "filename": file.get("filename"),
                                    "status": file.get("status"),
                                    "additions": file.get("additions"),
                                    "deletions": file.get("deletions"),
                                    "changes": file.get("changes"),
                                    "patch": file.get("patch").and_then(Value::as_str).map(|patch| patch.chars().take(4000).collect::<String>()),
                                })
                            })
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default();
                let mut summary = summary_pull(&pull);
                if let Some(object) = summary.as_object_mut() {
                    object.insert(
                        "body".to_owned(),
                        pull.get("body").cloned().unwrap_or(Value::Null),
                    );
                    object.insert(
                        "additions".to_owned(),
                        pull.get("additions").cloned().unwrap_or(Value::Null),
                    );
                    object.insert(
                        "deletions".to_owned(),
                        pull.get("deletions").cloned().unwrap_or(Value::Null),
                    );
                    object.insert(
                        "changed_files".to_owned(),
                        pull.get("changed_files").cloned().unwrap_or(Value::Null),
                    );
                    object.insert(
                        "mergeable".to_owned(),
                        pull.get("mergeable").cloned().unwrap_or(Value::Null),
                    );
                }
                Ok(output(json!({"pull_request": summary, "files": files})))
            }
            "list_branches" => {
                let (owner, repo) = repository(&args)?;
                let mut segments = repo_segments(&owner, &repo);
                segments.push("branches");
                let value = self
                    .api
                    .send(
                        Method::GET,
                        &segments,
                        &[
                            ("per_page", query_per_page(&args)),
                            ("page", query_page(&args)),
                        ],
                        None,
                    )
                    .await?;
                let branches = value
                    .as_array()
                    .map(|items| {
                        items
                            .iter()
                            .map(|branch| {
                                json!({
                                    "name": branch.get("name"),
                                    "sha": branch.pointer("/commit/sha"),
                                    "protected": branch.get("protected"),
                                })
                            })
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default();
                Ok(output(json!({"branches": branches})))
            }
            "read_file" => {
                let (owner, repo) = repository(&args)?;
                let path = validate_relative_path(required_string(&args, "path")?)?;
                let mut segments = repo_segments(&owner, &repo);
                segments.push("contents");
                segments.extend(path.iter().map(String::as_str));
                let query = optional_string(&args, "ref")
                    .map(|reference| vec![("ref", reference.to_owned())])
                    .unwrap_or_default();
                let value = self.api.send(Method::GET, &segments, &query, None).await?;
                if let Some(items) = value.as_array() {
                    let entries = items
                        .iter()
                        .map(|item| {
                            json!({
                                "name": item.get("name"),
                                "path": item.get("path"),
                                "type": item.get("type"),
                                "size": item.get("size"),
                                "sha": item.get("sha"),
                            })
                        })
                        .collect::<Vec<_>>();
                    return Ok(output(json!({"directory": entries})));
                }
                let encoding = value.get("encoding").and_then(Value::as_str).unwrap_or("");
                let raw = value.get("content").and_then(Value::as_str).unwrap_or("");
                let decoded = if encoding == "base64" {
                    STANDARD
                        .decode(
                            raw.chars()
                                .filter(|ch| !ch.is_ascii_whitespace())
                                .collect::<String>(),
                        )
                        .ok()
                } else {
                    None
                };
                let (content, content_encoding, truncated) = match decoded {
                    Some(bytes) => match String::from_utf8(bytes) {
                        Ok(text) => {
                            let (content, truncated) =
                                truncate_with_limit(&text, MAX_FILE_CONTENT_CHARS);
                            (Some(content), "utf-8", truncated)
                        }
                        Err(err) => {
                            let (content, truncated) = truncate_with_limit(
                                &STANDARD.encode(err.into_bytes()),
                                MAX_FILE_CONTENT_CHARS,
                            );
                            (Some(content), "base64", truncated)
                        }
                    },
                    None => (None, encoding, false),
                };
                Ok(output(json!({
                    "path": value.get("path"),
                    "sha": value.get("sha"),
                    "size": value.get("size"),
                    "html_url": value.get("html_url"),
                    "encoding": content_encoding,
                    "content": content,
                    "truncated": truncated,
                })))
            }
            other => Err(ToolError::InvalidArguments(format!(
                "unsupported GitHub read action {other}"
            ))),
        }
    }
}

#[async_trait]
impl Tool for GitHubWriteTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "github_write".to_owned(),
            description: "Make approved changes to the connected GitHub account: create branches, create or update files, open pull requests and comment on issues or pull requests.".to_owned(),
            schema: json!({
                "type": "object",
                "properties": {
                    "action": {
                        "enum": ["create_branch", "commit_files", "put_file", "create_pull_request", "comment_issue"]
                    },
                    "owner": {"type": "string"},
                    "repo": {"type": "string"},
                    "branch": {"type": "string"},
                    "from": {"type": "string"},
                    "path": {"type": "string"},
                    "content": {"type": "string"},
                    "message": {"type": "string"},
                    "sha": {"type": "string"},
                    "title": {"type": "string"},
                    "head": {"type": "string"},
                    "base": {"type": "string"},
                    "body": {"type": "string"},
                    "draft": {"type": "boolean"},
                    "number": {"type": "integer", "minimum": 1},
                    "files": {
                        "type": "array",
                        "minItems": 1,
                        "maxItems": 50,
                        "items": {
                            "type": "object",
                            "properties": {
                                "path": {"type": "string"},
                                "content": {"type": "string"}
                            },
                            "required": ["path", "content"]
                        }
                    }
                },
                "required": ["action"]
            }),
        }
    }

    fn approval(&self) -> ApprovalPolicy {
        ApprovalPolicy::Ask
    }

    async fn execute(&self, _ctx: &ToolContext, args: Value) -> Result<ToolOutput, ToolError> {
        let action = required_string(&args, "action")?;
        match action {
            "create_branch" => {
                let (owner, repo) = repository(&args)?;
                let branch = validate_branch(required_string(&args, "branch")?, "branch")?;
                let from =
                    validate_branch(optional_string(&args, "from").unwrap_or("main"), "from")?;
                let mut segments = repo_segments(&owner, &repo);
                segments.extend(["git", "ref", "heads"]);
                let from_parts = from.split('/').collect::<Vec<_>>();
                segments.extend(from_parts);
                let reference = self.api.send(Method::GET, &segments, &[], None).await?;
                let sha = reference
                    .pointer("/object/sha")
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        ToolError::Daemon("GitHub ref response omitted object.sha".to_owned())
                    })?;
                let mut segments = repo_segments(&owner, &repo);
                segments.extend(["git", "refs"]);
                let created = self
                    .api
                    .send(
                        Method::POST,
                        &segments,
                        &[],
                        Some(json!({"ref": format!("refs/heads/{branch}"), "sha": sha})),
                    )
                    .await?;
                Ok(output(json!({
                    "ref": created.get("ref"),
                    "sha": created.pointer("/object/sha"),
                })))
            }
            "commit_files" => {
                let (owner, repo) = repository(&args)?;
                let branch = validate_branch(required_string(&args, "branch")?, "branch")?;
                let message = required_string(&args, "message")?;
                if message.chars().count() > 500 {
                    return Err(ToolError::InvalidArguments(
                        "message must be at most 500 characters".to_owned(),
                    ));
                }
                let files = commit_files(&args)?;
                let mut segments = repo_segments(&owner, &repo);
                segments.extend(["git", "ref", "heads"]);
                let branch_parts = branch.split('/').collect::<Vec<_>>();
                segments.extend(branch_parts.iter().copied());
                let reference = self.api.send(Method::GET, &segments, &[], None).await?;
                let parent_sha = reference
                    .pointer("/object/sha")
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        ToolError::Daemon("GitHub ref response omitted object.sha".to_owned())
                    })?
                    .to_owned();
                let mut segments = repo_segments(&owner, &repo);
                segments.extend(["git", "commits"]);
                segments.push(&parent_sha);
                let parent = self.api.send(Method::GET, &segments, &[], None).await?;
                let base_tree = parent
                    .pointer("/tree/sha")
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        ToolError::Daemon("GitHub commit response omitted tree.sha".to_owned())
                    })?
                    .to_owned();

                let mut tree = Vec::with_capacity(files.len());
                for (path, content) in &files {
                    let mut segments = repo_segments(&owner, &repo);
                    segments.extend(["git", "blobs"]);
                    let blob = self
                        .api
                        .send(
                            Method::POST,
                            &segments,
                            &[],
                            Some(json!({
                                "content": STANDARD.encode(content.as_bytes()),
                                "encoding": "base64",
                            })),
                        )
                        .await?;
                    let sha = blob.get("sha").and_then(Value::as_str).ok_or_else(|| {
                        ToolError::Daemon("GitHub blob response omitted sha".to_owned())
                    })?;
                    tree.push(json!({
                        "path": path,
                        "mode": "100644",
                        "type": "blob",
                        "sha": sha,
                    }));
                }
                let mut segments = repo_segments(&owner, &repo);
                segments.extend(["git", "trees"]);
                let created_tree = self
                    .api
                    .send(
                        Method::POST,
                        &segments,
                        &[],
                        Some(json!({"base_tree": base_tree, "tree": tree})),
                    )
                    .await?;
                let tree_sha = created_tree
                    .get("sha")
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        ToolError::Daemon("GitHub tree response omitted sha".to_owned())
                    })?
                    .to_owned();
                let mut segments = repo_segments(&owner, &repo);
                segments.extend(["git", "commits"]);
                let created_commit = self
                    .api
                    .send(
                        Method::POST,
                        &segments,
                        &[],
                        Some(json!({
                            "message": message,
                            "tree": &tree_sha,
                            "parents": [&parent_sha],
                        })),
                    )
                    .await?;
                let commit_sha = created_commit
                    .get("sha")
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        ToolError::Daemon("GitHub commit response omitted sha".to_owned())
                    })?
                    .to_owned();
                let mut segments = repo_segments(&owner, &repo);
                segments.extend(["git", "refs", "heads"]);
                segments.extend(branch_parts);
                self.api
                    .send(
                        Method::PATCH,
                        &segments,
                        &[],
                        Some(json!({"sha": &commit_sha, "force": false})),
                    )
                    .await?;
                Ok(output(json!({
                    "branch": branch,
                    "commit_sha": commit_sha,
                    "tree_sha": tree_sha,
                    "files": files.iter().map(|(path, _)| path).collect::<Vec<_>>(),
                })))
            }
            "put_file" => {
                let (owner, repo) = repository(&args)?;
                let path = validate_relative_path(required_string(&args, "path")?)?;
                let content = args
                    .get("content")
                    .and_then(Value::as_str)
                    .ok_or_else(|| ToolError::InvalidArguments("content is required".to_owned()))?;
                if content.len() > 5 * 1024 * 1024 {
                    return Err(ToolError::InvalidArguments(
                        "content exceeds the 5 MiB GitHub file limit".to_owned(),
                    ));
                }
                let message = required_string(&args, "message")?;
                if message.chars().count() > 500 {
                    return Err(ToolError::InvalidArguments(
                        "message must be at most 500 characters".to_owned(),
                    ));
                }
                let branch = validate_branch(required_string(&args, "branch")?, "branch")?;
                let mut sha = optional_string(&args, "sha").map(str::to_owned);
                if sha.is_none() {
                    let mut segments = repo_segments(&owner, &repo);
                    segments.push("contents");
                    segments.extend(path.iter().map(String::as_str));
                    match self
                        .api
                        .send(Method::GET, &segments, &[("ref", branch.clone())], None)
                        .await
                    {
                        Ok(existing) => {
                            sha = existing
                                .get("sha")
                                .and_then(Value::as_str)
                                .map(str::to_owned);
                        }
                        Err(ToolError::Daemon(message)) if message.contains("GitHub API 404") => {}
                        Err(err) => return Err(err),
                    }
                }
                let mut segments = repo_segments(&owner, &repo);
                segments.push("contents");
                segments.extend(path.iter().map(String::as_str));
                let mut body = json!({
                    "message": message,
                    "content": STANDARD.encode(content.as_bytes()),
                    "branch": branch,
                });
                if let Some(sha) = sha {
                    body["sha"] = json!(sha);
                }
                let result = self
                    .api
                    .send(Method::PUT, &segments, &[], Some(body))
                    .await?;
                Ok(output(json!({
                    "path": result.pointer("/content/path"),
                    "sha": result.pointer("/content/sha"),
                    "commit_sha": result.get("commit").and_then(|commit| commit.get("sha")),
                    "html_url": result.pointer("/content/html_url"),
                })))
            }
            "create_pull_request" => {
                let (owner, repo) = repository(&args)?;
                let title = required_string(&args, "title")?;
                if title.chars().count() > 500 {
                    return Err(ToolError::InvalidArguments(
                        "title must be at most 500 characters".to_owned(),
                    ));
                }
                let head = validate_branch(required_string(&args, "head")?, "head")?;
                let base = validate_branch(required_string(&args, "base")?, "base")?;
                let mut segments = repo_segments(&owner, &repo);
                segments.push("pulls");
                let mut body = json!({"title": title, "head": head, "base": base});
                if let Some(description) = optional_string(&args, "body") {
                    body["body"] = json!(description);
                }
                if let Some(draft) = args.get("draft").and_then(Value::as_bool) {
                    body["draft"] = json!(draft);
                }
                let pull = self
                    .api
                    .send(Method::POST, &segments, &[], Some(body))
                    .await?;
                Ok(output(json!({
                    "number": pull.get("number"),
                    "title": pull.get("title"),
                    "state": pull.get("state"),
                    "draft": pull.get("draft"),
                    "html_url": pull.get("html_url"),
                })))
            }
            "comment_issue" => {
                let (owner, repo) = repository(&args)?;
                let number = args
                    .get("number")
                    .and_then(Value::as_u64)
                    .filter(|value| *value > 0)
                    .ok_or_else(|| {
                        ToolError::InvalidArguments("number must be a positive integer".to_owned())
                    })?;
                let comment = required_string(&args, "body")?;
                let mut segments = repo_segments(&owner, &repo);
                segments.push("issues");
                let number_segment = number.to_string();
                segments.push(&number_segment);
                segments.push("comments");
                let created = self
                    .api
                    .send(Method::POST, &segments, &[], Some(json!({"body": comment})))
                    .await?;
                Ok(output(json!({
                    "id": created.get("id"),
                    "html_url": created.get("html_url"),
                    "created_at": created.get("created_at"),
                })))
            }
            other => Err(ToolError::InvalidArguments(format!(
                "unsupported GitHub write action {other}"
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ToolExecutor, ToolRegistry};
    use axum::body::to_bytes;
    use axum::extract::Request;
    use axum::http::{StatusCode, header};
    use axum::response::{IntoResponse, Response};
    use lanting_types::{RunId, SessionId, SpaceId, TenantId, UserId};
    use uuid::Uuid;

    fn context() -> ToolContext {
        ToolContext {
            tenant_id: TenantId::new(Uuid::new_v4()),
            space_id: SpaceId::new(Uuid::new_v4()),
            session_id: SessionId::new(Uuid::new_v4()),
            run_id: RunId::new(Uuid::new_v4()),
            user_id: Some(UserId::new(Uuid::new_v4())),
            agent_id: None,
            computer_id: None,
            workspace_root: None,
            permission_mode: "request".to_owned(),
        }
    }

    async fn mock_github(request: Request) -> Response {
        assert_eq!(
            request
                .headers()
                .get(header::AUTHORIZATION)
                .and_then(|value| value.to_str().ok()),
            Some("Bearer placeholder-token")
        );
        let method = request.method().clone();
        let path = request.uri().path().to_owned();
        let body = to_bytes(request.into_body(), 2 * 1024 * 1024)
            .await
            .expect("read request body");
        let json_body: Value = if body.is_empty() {
            json!({})
        } else {
            serde_json::from_slice(&body).expect("JSON request body")
        };
        match (method.as_str(), path.as_str()) {
            ("GET", "/user/repos") => axum::Json(json!([{
                "full_name": "acme/demo",
                "private": true,
                "description": "Demo repository",
                "default_branch": "main",
                "html_url": "https://github.example.invalid/acme/demo",
                "updated_at": "2026-01-01T00:00:00Z"
            }]))
            .into_response(),
            ("GET", "/search/repositories") => axum::Json(json!({
                "total_count": 1,
                "items": [{
                    "full_name": "acme/demo",
                    "private": true,
                    "description": "Demo repository",
                    "default_branch": "main",
                    "html_url": "https://github.example.invalid/acme/demo",
                    "updated_at": "2026-01-01T00:00:00Z"
                }]
            }))
            .into_response(),
            ("GET", "/repos/acme/demo/contents/README.md") => axum::Json(json!({
                "type": "file",
                "path": "README.md",
                "sha": "file-sha",
                "size": 6,
                "html_url": "https://github.example.invalid/acme/demo/blob/main/README.md",
                "encoding": "base64",
                "content": "aGVsbG8K"
            }))
            .into_response(),
            ("GET", "/repos/acme/demo/branches") => axum::Json(json!([{
                "name": "main",
                "protected": true,
                "commit": {"sha": "base-sha"}
            }]))
            .into_response(),
            ("GET", "/repos/acme/demo/issues/12") => axum::Json(json!({
                "number": 12,
                "title": "Fix parser",
                "state": "open",
                "user": {"login": "reporter"},
                "body": "Parser drops the final token.",
                "labels": [{"name": "bug"}],
                "html_url": "https://github.example.invalid/acme/demo/issues/12",
                "updated_at": "2026-01-01T00:00:00Z"
            }))
            .into_response(),
            ("GET", "/repos/acme/demo/issues/12/comments") => axum::Json(json!([{
                "user": {"login": "maintainer"},
                "body": "Please add a regression test.",
                "created_at": "2026-01-02T00:00:00Z",
                "html_url": "https://github.example.invalid/acme/demo/issues/12#issuecomment-1"
            }]))
            .into_response(),
            ("POST", "/repos/acme/demo/issues/12/comments") => {
                assert_eq!(json_body["body"], json!("Opened a fix PR."));
                axum::Json(json!({
                    "id": 99,
                    "html_url": "https://github.example.invalid/acme/demo/issues/12#issuecomment-99",
                    "created_at": "2026-01-03T00:00:00Z"
                }))
                .into_response()
            }
            ("GET", "/repos/acme/demo/pulls/7") => axum::Json(json!({
                "number": 7,
                "title": "Add feature",
                "state": "open",
                "draft": false,
                "user": {"login": "octo-test"},
                "head": {"ref": "feature/test"},
                "base": {"ref": "main"},
                "body": "Implements the feature.",
                "additions": 10,
                "deletions": 2,
                "changed_files": 1,
                "mergeable": true,
                "html_url": "https://github.example.invalid/acme/demo/pull/7",
                "updated_at": "2026-01-03T00:00:00Z"
            }))
            .into_response(),
            ("GET", "/repos/acme/demo/pulls/7/files") => axum::Json(json!([{
                "filename": "src/new.rs",
                "status": "added",
                "additions": 10,
                "deletions": 2,
                "changes": 12,
                "patch": "@@ -0,0 +1 @@\n+public fun"
            }]))
            .into_response(),
            ("GET", "/repos/acme/demo/git/ref/heads/main") => {
                axum::Json(json!({"object": {"sha": "base-sha"}})).into_response()
            }
            ("GET", "/repos/acme/demo/git/ref/heads/feature/test") => {
                axum::Json(json!({"object": {"sha": "parent-sha"}})).into_response()
            }
            ("POST", "/repos/acme/demo/git/refs") => {
                assert_eq!(json_body["ref"], json!("refs/heads/feature/test"));
                assert_eq!(json_body["sha"], json!("base-sha"));
                axum::Json(json!({"ref": "refs/heads/feature/test", "object": {"sha": "base-sha"}}))
                    .into_response()
            }
            ("GET", "/repos/acme/demo/git/commits/parent-sha") => {
                axum::Json(json!({"tree": {"sha": "base-tree"}})).into_response()
            }
            ("POST", "/repos/acme/demo/git/blobs") => {
                assert_eq!(json_body["encoding"], json!("base64"));
                assert!(json_body["content"].as_str().is_some());
                axum::Json(json!({"sha": "blob-sha"})).into_response()
            }
            ("POST", "/repos/acme/demo/git/trees") => {
                assert_eq!(json_body["base_tree"], json!("base-tree"));
                assert_eq!(json_body["tree"].as_array().unwrap().len(), 2);
                axum::Json(json!({"sha": "new-tree"})).into_response()
            }
            ("POST", "/repos/acme/demo/git/commits") => {
                assert_eq!(json_body["message"], json!("update two files"));
                assert_eq!(json_body["tree"], json!("new-tree"));
                assert_eq!(json_body["parents"], json!(["parent-sha"]));
                axum::Json(json!({"sha": "atomic-commit"})).into_response()
            }
            ("PATCH", "/repos/acme/demo/git/refs/heads/feature/test") => {
                assert_eq!(json_body["sha"], json!("atomic-commit"));
                assert_eq!(json_body["force"], json!(false));
                axum::Json(json!({
                    "ref": "refs/heads/feature/test",
                    "object": {"sha": "atomic-commit"}
                }))
                .into_response()
            }
            ("GET", "/repos/acme/demo/contents/src/new.rs") => (
                StatusCode::NOT_FOUND,
                axum::Json(json!({"message": "Not Found"})),
            )
                .into_response(),
            ("PUT", "/repos/acme/demo/contents/src/new.rs") => {
                assert_eq!(json_body["message"], json!("add source"));
                assert_eq!(json_body["branch"], json!("feature/test"));
                assert_eq!(json_body["content"], json!("cHVibGljIGZ1bg=="));
                axum::Json(json!({
                    "content": {
                        "path": "src/new.rs",
                        "sha": "new-file-sha",
                        "html_url": "https://github.example.invalid/acme/demo/blob/feature/test/src/new.rs"
                    },
                    "commit": {"sha": "commit-sha"}
                }))
                .into_response()
            }
            ("POST", "/repos/acme/demo/pulls") => {
                assert_eq!(json_body["title"], json!("Add feature"));
                assert_eq!(json_body["head"], json!("feature/test"));
                assert_eq!(json_body["base"], json!("main"));
                axum::Json(json!({
                    "number": 7,
                    "title": "Add feature",
                    "state": "open",
                    "draft": false,
                    "html_url": "https://github.example.invalid/acme/demo/pull/7"
                }))
                .into_response()
            }
            _ => (StatusCode::NOT_FOUND, axum::Json(json!({"message": path}))).into_response(),
        }
    }

    #[tokio::test]
    async fn github_tools_cover_repository_reads_and_approved_mutations() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind mock GitHub");
        let address = listener.local_addr().expect("mock GitHub address");
        tokio::spawn(async move {
            let app = axum::Router::new().fallback(mock_github);
            let _ = axum::serve(listener, app).await;
        });
        let registry =
            ToolRegistry::new().with_github_tools("placeholder-token", format!("http://{address}"));
        let specs = registry.specs();
        assert_eq!(specs.len(), 2);
        assert_eq!(registry.approval("github_read"), ApprovalPolicy::Auto);
        assert_eq!(registry.approval("github_write"), ApprovalPolicy::Ask);
        let ctx = context();

        let repos = registry
            .execute(
                &ctx,
                "github_read",
                json!({"action": "list_repositories", "per_page": 5}),
            )
            .await
            .expect("list repositories");
        assert!(repos.content.contains("acme/demo"));

        let searched = registry
            .execute(
                &ctx,
                "github_read",
                json!({"action": "search_repositories", "query": "demo in:name"}),
            )
            .await
            .expect("search repositories");
        assert!(searched.content.contains("total_count"));

        let file = registry
            .execute(
                &ctx,
                "github_read",
                json!({"action": "read_file", "owner": "acme", "repo": "demo", "path": "README.md"}),
            )
            .await
            .expect("read file");
        assert!(file.content.contains("hello"));

        let issue = registry
            .execute(
                &ctx,
                "github_read",
                json!({
                    "action": "get_issue",
                    "owner": "acme",
                    "repo": "demo",
                    "number": 12
                }),
            )
            .await
            .expect("read issue");
        assert!(issue.content.contains("Parser drops"));
        assert!(issue.content.contains("regression test"));

        let pull_details = registry
            .execute(
                &ctx,
                "github_read",
                json!({
                    "action": "get_pull_request",
                    "owner": "acme",
                    "repo": "demo",
                    "number": 7
                }),
            )
            .await
            .expect("read pull request");
        assert!(pull_details.content.contains("src/new.rs"));
        assert!(pull_details.content.contains("mergeable"));

        let branch = registry
            .execute(
                &ctx,
                "github_write",
                json!({
                    "action": "create_branch",
                    "owner": "acme",
                    "repo": "demo",
                    "branch": "feature/test"
                }),
            )
            .await
            .expect("create branch");
        assert!(branch.content.contains("base-sha"));

        let atomic = registry
            .execute(
                &ctx,
                "github_write",
                json!({
                    "action": "commit_files",
                    "owner": "acme",
                    "repo": "demo",
                    "branch": "feature/test",
                    "message": "update two files",
                    "files": [
                        {"path": "src/a.rs", "content": "pub fn a() {}"},
                        {"path": "src/b.rs", "content": "pub fn b() {}"}
                    ]
                }),
            )
            .await
            .expect("commit multiple files");
        assert!(atomic.content.contains("atomic-commit"));
        assert!(atomic.content.contains("src/a.rs"));

        let commit = registry
            .execute(
                &ctx,
                "github_write",
                json!({
                    "action": "put_file",
                    "owner": "acme",
                    "repo": "demo",
                    "path": "src/new.rs",
                    "content": "public fun",
                    "message": "add source",
                    "branch": "feature/test"
                }),
            )
            .await
            .expect("put file");
        assert!(commit.content.contains("commit-sha"));

        let pull = registry
            .execute(
                &ctx,
                "github_write",
                json!({
                    "action": "create_pull_request",
                    "owner": "acme",
                    "repo": "demo",
                    "title": "Add feature",
                    "head": "feature/test",
                    "base": "main"
                }),
            )
            .await
            .expect("create pull request");
        assert!(pull.content.contains("pull/7"));

        let comment = registry
            .execute(
                &ctx,
                "github_write",
                json!({
                    "action": "comment_issue",
                    "owner": "acme",
                    "repo": "demo",
                    "number": 12,
                    "body": "Opened a fix PR."
                }),
            )
            .await
            .expect("comment on issue");
        assert!(comment.content.contains("issuecomment-99"));

        let invalid = registry
            .execute(
                &ctx,
                "github_read",
                json!({
                    "action": "read_file",
                    "owner": "acme",
                    "repo": "demo",
                    "path": "../secret"
                }),
            )
            .await
            .expect_err("path traversal is rejected");
        assert!(matches!(invalid, ToolError::InvalidArguments(_)));
    }
}
