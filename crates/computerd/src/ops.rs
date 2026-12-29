//! Workspace-confined command execution and file operations.

use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::{Deserialize, Serialize};
use serde_json::json;
use thiserror::Error;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

/// Largest command output retained from either stream.
pub const MAX_OUTPUT_BYTES: usize = 256 * 1024;
/// Largest file read or write accepted by the daemon.
pub const MAX_FILE_BYTES: usize = 1024 * 1024;
/// Largest binary file read accepted by the daemon.
pub const MAX_BINARY_FILE_BYTES: usize = 25 * 1024 * 1024;
/// Longest command timeout accepted.
pub const MAX_TIMEOUT_MS: u64 = 600_000;
/// Largest stdin payload accepted by one command execution.
pub const MAX_COMMAND_STDIN_BYTES: usize = 1024 * 1024;

/// A workspace root that all file paths are confined to.
#[derive(Clone, Debug)]
pub struct Workspace {
    root: Arc<PathBuf>,
}

/// Error returned by a workspace operation.
#[derive(Debug, Error)]
pub enum OpsError {
    /// The requested path escaped the workspace or was otherwise invalid.
    #[error("invalid path: {0}")]
    InvalidPath(String),
    /// The requested path does not exist.
    #[error("not found: {0}")]
    NotFound(String),
    /// A file exceeded the configured size bound.
    #[error("{0}")]
    TooLarge(String),
    /// The command exceeded its timeout.
    #[error("command timed out")]
    Timeout,
    /// An operating-system error occurred.
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

impl IntoResponse for OpsError {
    fn into_response(self) -> Response {
        let status = match self {
            Self::InvalidPath(_) => StatusCode::BAD_REQUEST,
            Self::NotFound(_) => StatusCode::NOT_FOUND,
            Self::TooLarge(_) => StatusCode::PAYLOAD_TOO_LARGE,
            Self::Timeout => StatusCode::GATEWAY_TIMEOUT,
            Self::Io(_) => StatusCode::INTERNAL_SERVER_ERROR,
        };
        let code = match self {
            Self::InvalidPath(_) => "invalid_path",
            Self::NotFound(_) => "not_found",
            Self::TooLarge(_) => "too_large",
            Self::Timeout => "timeout",
            Self::Io(_) => "io_error",
        };
        (
            status,
            Json(json!({ "code": code, "message": self.to_string() })),
        )
            .into_response()
    }
}

impl Workspace {
    /// Creates a workspace rooted at `root`.
    pub async fn new(root: impl AsRef<Path>) -> Result<Self, std::io::Error> {
        tokio::fs::create_dir_all(root.as_ref()).await?;
        let canonical = tokio::fs::canonicalize(root.as_ref()).await?;
        Ok(Self {
            root: Arc::new(canonical),
        })
    }

    /// Root directory of the workspace.
    pub fn root(&self) -> &Path {
        self.root.as_path()
    }

    fn candidate(&self, requested: &str) -> Result<PathBuf, OpsError> {
        let requested = requested.trim();
        if requested.contains('\0') {
            return Err(OpsError::InvalidPath("path contains NUL".to_owned()));
        }
        let path = Path::new(if requested.is_empty() { "." } else { requested });
        let relative = if path.is_absolute() {
            path.strip_prefix(self.root())
                .map_err(|_| OpsError::InvalidPath("path is outside the workspace".to_owned()))?
        } else {
            path
        };
        let mut normalized = PathBuf::new();
        for component in relative.components() {
            match component {
                Component::CurDir => {}
                Component::Normal(part) => normalized.push(part),
                Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                    return Err(OpsError::InvalidPath(
                        "path traversal is not allowed".to_owned(),
                    ));
                }
            }
        }
        Ok(self.root().join(normalized))
    }

    async fn resolve_existing(&self, requested: &str) -> Result<PathBuf, OpsError> {
        let candidate = self.candidate(requested)?;
        let canonical =
            tokio::fs::canonicalize(&candidate)
                .await
                .map_err(|err| match err.kind() {
                    std::io::ErrorKind::NotFound => OpsError::NotFound(requested.to_owned()),
                    _ => OpsError::Io(err),
                })?;
        if !canonical.starts_with(self.root()) {
            return Err(OpsError::InvalidPath(
                "symlink points outside the workspace".to_owned(),
            ));
        }
        Ok(canonical)
    }

    async fn resolve_for_write(&self, requested: &str) -> Result<PathBuf, OpsError> {
        let candidate = self.candidate(requested)?;
        if candidate == self.root() {
            return Err(OpsError::InvalidPath(
                "cannot overwrite the workspace root".to_owned(),
            ));
        }
        if candidate.exists() {
            return self.resolve_existing(requested).await;
        }
        let parent = candidate
            .parent()
            .ok_or_else(|| OpsError::InvalidPath("path has no parent".to_owned()))?;
        // Check the nearest existing ancestor before creating directories so a
        // symlinked parent cannot make `create_dir_all` write outside the root.
        let mut ancestor = parent;
        while !ancestor.exists() {
            ancestor = ancestor
                .parent()
                .ok_or_else(|| OpsError::InvalidPath("path has no existing ancestor".to_owned()))?;
        }
        let canonical_ancestor = tokio::fs::canonicalize(ancestor).await?;
        if !canonical_ancestor.starts_with(self.root()) {
            return Err(OpsError::InvalidPath(
                "parent points outside the workspace".to_owned(),
            ));
        }
        tokio::fs::create_dir_all(parent).await?;
        let canonical_parent = tokio::fs::canonicalize(parent).await?;
        if !canonical_parent.starts_with(self.root()) {
            return Err(OpsError::InvalidPath(
                "parent points outside the workspace".to_owned(),
            ));
        }
        let name = candidate
            .file_name()
            .ok_or_else(|| OpsError::InvalidPath("path has no file name".to_owned()))?;
        Ok(canonical_parent.join(name))
    }

    /// Runs `command` through `/bin/sh -c` inside the workspace.
    pub async fn exec(&self, request: ExecRequest) -> Result<ExecResponse, OpsError> {
        let command = request.command.trim();
        if command.is_empty() {
            return Err(OpsError::InvalidPath("command is empty".to_owned()));
        }
        let cwd = self
            .resolve_existing(request.cwd.as_deref().unwrap_or("."))
            .await?;
        if !tokio::fs::metadata(&cwd).await?.is_dir() {
            return Err(OpsError::InvalidPath("cwd is not a directory".to_owned()));
        }
        let timeout_ms = request
            .timeout_ms
            .unwrap_or(30_000)
            .clamp(1, MAX_TIMEOUT_MS);
        if request
            .stdin
            .as_ref()
            .is_some_and(|stdin| stdin.len() > MAX_COMMAND_STDIN_BYTES)
        {
            return Err(OpsError::TooLarge(format!(
                "command stdin exceeds {MAX_COMMAND_STDIN_BYTES} bytes"
            )));
        }

        let mut process = Command::new("/bin/sh");
        process
            .arg("-c")
            .arg(command)
            .current_dir(cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let operation = async move {
            let mut child = process.spawn()?;
            if let Some(input) = request.stdin {
                if let Some(mut stdin) = child.stdin.take() {
                    stdin.write_all(input.as_bytes()).await?;
                }
            } else {
                drop(child.stdin.take());
            }
            child.wait_with_output().await
        };
        let output = tokio::time::timeout(Duration::from_millis(timeout_ms), operation)
            .await
            .map_err(|_| OpsError::Timeout)??;

        let (stdout, stdout_truncated) = truncate(output.stdout);
        let (stderr, stderr_truncated) = truncate(output.stderr);
        Ok(ExecResponse {
            stdout: String::from_utf8_lossy(&stdout).into_owned(),
            stderr: String::from_utf8_lossy(&stderr).into_owned(),
            exit_code: output.status.code(),
            stdout_truncated,
            stderr_truncated,
        })
    }

    /// Lists one directory under the workspace.
    pub async fn list(&self, requested: &str) -> Result<FsListing, OpsError> {
        let path = self.resolve_existing(requested).await?;
        if !tokio::fs::metadata(&path).await?.is_dir() {
            return Err(OpsError::InvalidPath("path is not a directory".to_owned()));
        }
        let mut entries = Vec::new();
        let mut reader = tokio::fs::read_dir(&path).await?;
        while let Some(entry) = reader.next_entry().await? {
            let metadata = entry.metadata().await?;
            entries.push(FsEntry {
                name: entry.file_name().to_string_lossy().into_owned(),
                kind: if metadata.is_dir() {
                    "directory"
                } else if metadata.is_file() {
                    "file"
                } else {
                    "other"
                }
                .to_owned(),
                size: metadata.len(),
            });
        }
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        let relative = path
            .strip_prefix(self.root())
            .unwrap_or(Path::new(""))
            .to_string_lossy()
            .into_owned();
        Ok(FsListing {
            path: if relative.is_empty() {
                ".".to_owned()
            } else {
                relative
            },
            entries,
        })
    }

    /// Reads a UTF-8 file under the workspace.
    pub async fn read(&self, requested: &str) -> Result<FsContent, OpsError> {
        let path = self.resolve_existing(requested).await?;
        let metadata = tokio::fs::metadata(&path).await?;
        if !metadata.is_file() {
            return Err(OpsError::InvalidPath("path is not a file".to_owned()));
        }
        if metadata.len() as usize > MAX_FILE_BYTES {
            return Err(OpsError::TooLarge(format!(
                "file is larger than {MAX_FILE_BYTES} bytes"
            )));
        }
        let bytes = tokio::fs::read(&path).await?;
        Ok(FsContent {
            path: requested.to_owned(),
            content: String::from_utf8_lossy(&bytes).into_owned(),
            size: bytes.len(),
        })
    }

    /// Reads a binary file under the workspace as Base64.
    pub async fn read_bytes(&self, requested: &str) -> Result<FsBytes, OpsError> {
        let path = self.resolve_existing(requested).await?;
        let metadata = tokio::fs::metadata(&path).await?;
        if !metadata.is_file() {
            return Err(OpsError::InvalidPath("path is not a file".to_owned()));
        }
        if metadata.len() > MAX_BINARY_FILE_BYTES as u64 {
            return Err(OpsError::TooLarge(format!(
                "file is larger than {MAX_BINARY_FILE_BYTES} bytes"
            )));
        }
        let bytes = tokio::fs::read(&path).await?;
        if bytes.len() > MAX_BINARY_FILE_BYTES {
            return Err(OpsError::TooLarge(format!(
                "file is larger than {MAX_BINARY_FILE_BYTES} bytes"
            )));
        }
        Ok(FsBytes {
            path: requested.to_owned(),
            data_base64: STANDARD.encode(&bytes),
            size: bytes.len(),
        })
    }

    /// Writes a UTF-8 file under the workspace.
    pub async fn write(&self, request: FsWriteRequest) -> Result<(), OpsError> {
        if request.content.len() > MAX_FILE_BYTES {
            return Err(OpsError::TooLarge(format!(
                "file is larger than {MAX_FILE_BYTES} bytes"
            )));
        }
        let path = self.resolve_for_write(&request.path).await?;
        tokio::fs::write(path, request.content).await?;
        Ok(())
    }
}

fn truncate(mut bytes: Vec<u8>) -> (Vec<u8>, bool) {
    let truncated = bytes.len() > MAX_OUTPUT_BYTES;
    bytes.truncate(MAX_OUTPUT_BYTES);
    (bytes, truncated)
}

/// Request body of `POST /exec`.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ExecRequest {
    /// Shell command.
    pub command: String,
    /// Optional cwd relative to the workspace.
    #[serde(default)]
    pub cwd: Option<String>,
    /// Optional timeout in milliseconds.
    #[serde(default)]
    pub timeout_ms: Option<u64>,
    /// Optional bytes written to the process standard input.
    #[serde(default)]
    pub stdin: Option<String>,
}

/// Result of `POST /exec`.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct ExecResponse {
    /// Captured standard output.
    pub stdout: String,
    /// Captured standard error.
    pub stderr: String,
    /// Process exit code.
    pub exit_code: Option<i32>,
    /// Whether stdout was truncated.
    pub stdout_truncated: bool,
    /// Whether stderr was truncated.
    pub stderr_truncated: bool,
}

/// One directory entry.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct FsEntry {
    /// Base name.
    pub name: String,
    /// `file`, `directory`, or `other`.
    pub kind: String,
    /// Size in bytes.
    pub size: u64,
}

/// Result of `GET /fs`.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct FsListing {
    /// Workspace-relative directory.
    pub path: String,
    /// Entries sorted by name.
    pub entries: Vec<FsEntry>,
}

/// Result of `GET /fs/read`.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct FsContent {
    /// Requested path.
    pub path: String,
    /// UTF-8 file text (invalid bytes replaced).
    pub content: String,
    /// Size in bytes.
    pub size: usize,
}

/// Result of `GET /fs/read-bytes`.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct FsBytes {
    /// Requested path.
    pub path: String,
    /// Base64-encoded file bytes.
    pub data_base64: String,
    /// Size in bytes.
    pub size: usize,
}

/// Request body of `PUT /fs/write`.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct FsWriteRequest {
    /// Workspace-relative file path.
    pub path: String,
    /// UTF-8 file text.
    pub content: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn paths_cannot_escape_the_workspace() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = Workspace::new(dir.path()).await.unwrap();

        assert!(matches!(
            workspace.read("../outside").await,
            Err(OpsError::InvalidPath(_))
        ));
        assert!(matches!(
            workspace.read("/etc/passwd").await,
            Err(OpsError::InvalidPath(_))
        ));
    }

    #[tokio::test]
    async fn files_can_be_written_listed_and_read() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = Workspace::new(dir.path()).await.unwrap();
        workspace
            .write(FsWriteRequest {
                path: "src/demo.txt".to_owned(),
                content: "hello".to_owned(),
            })
            .await
            .unwrap();

        let listing = workspace.list(".").await.unwrap();
        assert_eq!(listing.entries[0].name, "src");
        let content = workspace.read("src/demo.txt").await.unwrap();
        assert_eq!(content.content, "hello");
    }

    #[tokio::test]
    async fn binary_files_round_trip_without_loss() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = Workspace::new(dir.path()).await.unwrap();
        let bytes: Vec<u8> = (0..=u8::MAX).collect();
        tokio::fs::write(dir.path().join("all-bytes.bin"), &bytes)
            .await
            .unwrap();

        let response = workspace.read_bytes("all-bytes.bin").await.unwrap();

        assert_eq!(response.path, "all-bytes.bin");
        assert_eq!(response.size, bytes.len());
        assert_eq!(STANDARD.decode(response.data_base64).unwrap(), bytes);
    }

    #[tokio::test]
    async fn binary_files_over_the_limit_are_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = Workspace::new(dir.path()).await.unwrap();
        let path = dir.path().join("too-large.bin");
        std::fs::File::create(&path)
            .unwrap()
            .set_len((MAX_BINARY_FILE_BYTES + 1) as u64)
            .unwrap();

        assert!(matches!(
            workspace.read_bytes("too-large.bin").await,
            Err(OpsError::TooLarge(_))
        ));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn writes_cannot_follow_a_symlink_outside_the_workspace() {
        use std::os::unix::fs::symlink;

        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let workspace = Workspace::new(dir.path()).await.unwrap();
        symlink(outside.path(), dir.path().join("escape")).unwrap();

        let result = workspace
            .write(FsWriteRequest {
                path: "escape/new/file.txt".to_owned(),
                content: "blocked".to_owned(),
            })
            .await;
        assert!(matches!(result, Err(OpsError::InvalidPath(_))));
        assert!(!outside.path().join("new").exists());
    }

    #[tokio::test]
    async fn exec_runs_inside_the_workspace() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = Workspace::new(dir.path()).await.unwrap();
        workspace
            .write(FsWriteRequest {
                path: "note.txt".to_owned(),
                content: "lanting".to_owned(),
            })
            .await
            .unwrap();
        let result = workspace
            .exec(ExecRequest {
                command: "cat note.txt".to_owned(),
                cwd: None,
                timeout_ms: Some(5_000),
                stdin: None,
            })
            .await
            .unwrap();
        assert_eq!(result.exit_code, Some(0));
        assert_eq!(result.stdout, "lanting");
    }

    #[tokio::test]
    async fn exec_forwards_stdin_to_the_command() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = Workspace::new(dir.path()).await.unwrap();
        let result = workspace
            .exec(ExecRequest {
                command: "cat".to_owned(),
                cwd: None,
                timeout_ms: Some(5_000),
                stdin: Some(r#"{"hook_event_name":"PreToolUse"}"#.to_owned()),
            })
            .await
            .unwrap();
        assert_eq!(result.exit_code, Some(0));
        assert_eq!(result.stdout, r#"{"hook_event_name":"PreToolUse"}"#);
    }
}
