//! Execution policy shared by the control plane and the local executor.
//!
//! A permission mode is not just an approval preference: it also determines
//! where a local operation is allowed to run. There is deliberately no API
//! for selecting a different target.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// User-visible permission modes retained by the chat API.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionMode {
    /// Sensitive calls wait for an explicit approval.
    Request,
    /// Safe calls are approved automatically.
    ApproveForMe,
    /// The run may use the signed-in user's host privileges.
    FullAccess,
}

impl PermissionMode {
    /// Stable value stored in run budgets and executor jobs.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Request => "request",
            Self::ApproveForMe => "approve_for_me",
            Self::FullAccess => "full_access",
        }
    }

    /// The only execution target valid for this mode.
    pub const fn required_target(self) -> ExecutionTarget {
        match self {
            Self::Request | Self::ApproveForMe => ExecutionTarget::LocalSandbox,
            Self::FullAccess => ExecutionTarget::LocalHost,
        }
    }

    /// Parses a stored permission value.
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "request" => Some(Self::Request),
            "approve_for_me" => Some(Self::ApproveForMe),
            "full_access" => Some(Self::FullAccess),
            _ => None,
        }
    }
}

/// Where the local executor is permitted to run an operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionTarget {
    /// OS-native isolation with only an explicitly granted workspace mounted.
    LocalSandbox,
    /// The signed-in user's host session.
    LocalHost,
}

impl ExecutionTarget {
    /// Stable protocol value.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::LocalSandbox => "local_sandbox",
            Self::LocalHost => "local_host",
        }
    }
}

/// A request that contradicts the mode/target table.
#[derive(Clone, Debug, Error, PartialEq, Eq)]
#[error("permission mode {mode:?} requires {required:?}, not {requested:?}")]
pub struct TargetMismatch {
    pub mode: PermissionMode,
    pub required: ExecutionTarget,
    pub requested: ExecutionTarget,
}

/// Validates the only valid permission-to-location mapping.
pub fn validate_target(
    mode: PermissionMode,
    requested: ExecutionTarget,
) -> Result<(), TargetMismatch> {
    let required = mode.required_target();
    if requested == required {
        Ok(())
    } else {
        Err(TargetMismatch {
            mode,
            required,
            requested,
        })
    }
}

/// Why a local sandbox cannot be created.
#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum SandboxError {
    #[error("this operating system has no configured sandbox adapter")]
    Unsupported,
    #[error("sandbox helper is unavailable: {0}")]
    Unavailable(String),
    #[error("workspace path must be absolute: {0}")]
    RelativeWorkspace(String),
    #[error("workspace path cannot be represented safely in a sandbox policy")]
    UnsafeWorkspace,
}

/// The executable and arguments for a sandboxed command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SandboxPlan {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub backend: &'static str,
}

/// A sandbox command constrained to one workspace.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SandboxCommand {
    pub program: String,
    pub args: Vec<String>,
    pub cwd: PathBuf,
}

/// Operation delivered to the desktop executor. Paths are relative to a
/// device-local workspace grant; the server never receives the absolute path.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LocalOperation {
    Exec {
        command: String,
        timeout_ms: Option<u64>,
    },
    List {
        path: String,
    },
    Read {
        path: String,
    },
    Write {
        path: String,
        content: String,
    },
    WriteBytes {
        path: String,
        content_base64: String,
    },
    Browser {
        request: serde_json::Value,
    },
}

/// A leased operation pulled by a paired desktop device.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalExecutorJob {
    pub id: uuid::Uuid,
    pub workspace_grant_id: uuid::Uuid,
    pub permission_mode: PermissionMode,
    pub execution_target: ExecutionTarget,
    pub operation: LocalOperation,
}

/// Result posted back for a leased operation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalExecutorResult {
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    #[serde(default)]
    pub timed_out: bool,
}

impl SandboxCommand {
    pub fn shell(workspace: &Path, command: &str) -> Result<Self, SandboxError> {
        if !workspace.is_absolute() {
            return Err(SandboxError::RelativeWorkspace(
                workspace.display().to_string(),
            ));
        }
        #[cfg(unix)]
        {
            Ok(Self {
                program: "/bin/sh".to_owned(),
                args: vec!["-c".to_owned(), command.to_owned()],
                cwd: workspace.to_owned(),
            })
        }
        #[cfg(windows)]
        {
            Ok(Self {
                program: "cmd.exe".to_owned(),
                args: vec![
                    "/D".to_owned(),
                    "/S".to_owned(),
                    "/C".to_owned(),
                    command.to_owned(),
                ],
                cwd: workspace.to_owned(),
            })
        }
    }
}

/// Builds the platform sandbox launch plan. No branch falls back to running
/// the command directly on the host.
pub fn sandbox_plan(
    workspace: &Path,
    command: &SandboxCommand,
) -> Result<SandboxPlan, SandboxError> {
    if !workspace.is_absolute() {
        return Err(SandboxError::RelativeWorkspace(
            workspace.display().to_string(),
        ));
    }
    #[cfg(target_os = "linux")]
    {
        linux_plan(workspace, command)
    }
    #[cfg(target_os = "macos")]
    {
        macos_plan(workspace, command)
    }
    #[cfg(windows)]
    {
        windows_plan(workspace, command)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    {
        let _ = (workspace, command);
        Err(SandboxError::Unsupported)
    }
}

#[cfg(target_os = "linux")]
fn linux_plan(workspace: &Path, command: &SandboxCommand) -> Result<SandboxPlan, SandboxError> {
    let workspace = workspace.to_str().ok_or(SandboxError::UnsafeWorkspace)?;
    if workspace.contains('\n') {
        return Err(SandboxError::UnsafeWorkspace);
    }
    let mut args = vec![
        "--die-with-parent".to_owned(),
        "--new-session".to_owned(),
        "--unshare-all".to_owned(),
        "--cap-drop".to_owned(),
        "ALL".to_owned(),
        "--proc".to_owned(),
        "/proc".to_owned(),
        "--dev".to_owned(),
        "/dev".to_owned(),
        "--tmpfs".to_owned(),
        "/tmp".to_owned(),
    ];
    for system in ["/usr", "/bin", "/lib", "/lib64"] {
        if Path::new(system).exists() {
            args.extend(["--ro-bind".to_owned(), system.to_owned(), system.to_owned()]);
        }
    }
    args.extend([
        "--bind".to_owned(),
        workspace.to_owned(),
        "/workspace".to_owned(),
        "--chdir".to_owned(),
        "/workspace".to_owned(),
        "--clearenv".to_owned(),
        "--".to_owned(),
        command.program.clone(),
    ]);
    args.extend(command.args.iter().cloned());
    Ok(SandboxPlan {
        program: PathBuf::from("bwrap"),
        args,
        backend: "linux-bubblewrap",
    })
}

#[cfg(target_os = "macos")]
fn macos_plan(workspace: &Path, command: &SandboxCommand) -> Result<SandboxPlan, SandboxError> {
    let workspace = workspace.to_str().ok_or(SandboxError::UnsafeWorkspace)?;
    if workspace.contains(['\n', '\r', '"', ')']) {
        return Err(SandboxError::UnsafeWorkspace);
    }
    let profile = format!(
        "(version 1)\
         (deny default)\
         (allow process-exec process-fork)\
         (allow sysctl-read mach-lookup)\
         (allow file-read* (subpath \"/System\") (subpath \"/usr\") \
                            (subpath \"/bin\") (subpath \"/private/tmp\") \
                            (subpath \"{workspace}\"))\
         (allow file-write* (subpath \"{workspace}\") \
                            (subpath \"/private/tmp\"))\
         (allow network* (local ip \"localhost:*\"))"
    );
    let mut args = vec!["-p".to_owned(), profile, command.program.clone()];
    args.extend(command.args.iter().cloned());
    Ok(SandboxPlan {
        program: PathBuf::from("/usr/bin/sandbox-exec"),
        args,
        backend: "macos-seatbelt",
    })
}

#[cfg(windows)]
fn windows_plan(workspace: &Path, command: &SandboxCommand) -> Result<SandboxPlan, SandboxError> {
    let helper = std::env::current_exe()
        .ok()
        .and_then(|path| {
            path.parent()
                .map(|parent| parent.join("lanting-sandbox-win.exe"))
        })
        .filter(|path| path.is_file())
        .ok_or_else(|| {
            SandboxError::Unavailable("lanting-sandbox-win.exe is not installed".to_owned())
        })?;
    let mut args = vec![
        "--workspace".to_owned(),
        workspace.to_string_lossy().into_owned(),
        "--".to_owned(),
        command.program.clone(),
    ];
    args.extend(command.args.iter().cloned());
    Ok(SandboxPlan {
        program: helper,
        args,
        backend: "windows-appcontainer",
    })
}

/// Performs a real sandbox launch; discovering an executable alone is not
/// considered sufficient.
pub async fn probe_sandbox() -> Result<&'static str, SandboxError> {
    let workspace = std::env::temp_dir();
    let command = SandboxCommand::shell(&workspace, "exit 0")?;
    let plan = sandbox_plan(&workspace, &command)?;
    let status = tokio::process::Command::new(&plan.program)
        .args(&plan.args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .await
        .map_err(|err| SandboxError::Unavailable(err.to_string()))?;
    if status.success() {
        Ok(plan.backend)
    } else {
        Err(SandboxError::Unavailable(format!(
            "{} probe exited with {}",
            plan.backend, status
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modes_have_one_unambiguous_target() {
        assert_eq!(
            PermissionMode::Request.required_target(),
            ExecutionTarget::LocalSandbox
        );
        assert_eq!(
            PermissionMode::ApproveForMe.required_target(),
            ExecutionTarget::LocalSandbox
        );
        assert_eq!(
            PermissionMode::FullAccess.required_target(),
            ExecutionTarget::LocalHost
        );
    }

    #[test]
    fn contradictory_mode_and_target_are_rejected() {
        let mismatch =
            validate_target(PermissionMode::ApproveForMe, ExecutionTarget::LocalHost).unwrap_err();
        assert_eq!(mismatch.required, ExecutionTarget::LocalSandbox);
        assert!(validate_target(PermissionMode::FullAccess, ExecutionTarget::LocalHost).is_ok());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_plan_isolates_network_and_mounts_only_workspace_writable() {
        let command = SandboxCommand::shell(Path::new("/tmp/work"), "id").unwrap();
        let plan = sandbox_plan(Path::new("/tmp/work"), &command).unwrap();
        assert_eq!(plan.backend, "linux-bubblewrap");
        assert!(
            plan.args
                .windows(2)
                .any(|pair| pair == ["--unshare-all", "--cap-drop"])
        );
        assert!(
            plan.args
                .windows(3)
                .any(|part| { part == ["--bind", "/tmp/work", "/workspace"] })
        );
        assert!(!plan.args.iter().any(|arg| arg == "--share-net"));
    }
}
