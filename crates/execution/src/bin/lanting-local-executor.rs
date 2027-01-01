//! Outbound desktop executor used by the Lanting desktop app.
//!
//! The process never listens on a network interface. It pairs with a device
//! token, long-polls the control plane, and independently validates every
//! permission-mode/execution-target pair before running a command.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use lanting_computerd::browser::{BrowserLaunch, BrowserManager, BrowserRequest};
use lanting_execution::{
    ExecutionTarget, LocalExecutorJob, LocalExecutorResult, LocalOperation, SandboxCommand,
    SandboxError, sandbox_plan, validate_target,
};
use serde::Deserialize;
use sha2::{Digest, Sha256};

const ENV_CONTROL_PLANE: &str = "LANTING_CONTROL_PLANE_URL";
const ENV_DEVICE_TOKEN: &str = "LANTING_DEVICE_TOKEN";
const ENV_GRANTS: &str = "LANTING_WORKSPACE_GRANTS";

#[derive(Debug, Deserialize)]
struct Config {
    control_plane_url: String,
    device_token: String,
    grants: HashMap<uuid::Uuid, PathBuf>,
}

impl Config {
    fn from_env() -> Result<Self, String> {
        let control_plane_url = std::env::var(ENV_CONTROL_PLANE)
            .map_err(|_| format!("{ENV_CONTROL_PLANE} is required"))?
            .trim_end_matches('/')
            .to_owned();
        let device_token = std::env::var(ENV_DEVICE_TOKEN)
            .map_err(|_| format!("{ENV_DEVICE_TOKEN} is required"))?;
        let grants: HashMap<String, PathBuf> =
            serde_json::from_str(&std::env::var(ENV_GRANTS).unwrap_or_else(|_| "{}".to_owned()))
                .map_err(|err| format!("{ENV_GRANTS} is invalid: {err}"))?;
        let grants = grants
            .into_iter()
            .map(|(id, path)| {
                id.parse::<uuid::Uuid>()
                    .map(|id| (id, path))
                    .map_err(|err| format!("invalid workspace grant id {id}: {err}"))
            })
            .collect::<Result<_, _>>()?;
        Ok(Self {
            control_plane_url,
            device_token,
            grants,
        })
    }
}

#[tokio::main]
async fn main() {
    if let Err(error) = run().await {
        eprintln!("local executor stopped: {error}");
        std::process::exit(1);
    }
}

async fn run() -> Result<(), String> {
    let config = Config::from_env()?;
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(60))
        .build()
        .map_err(|err| err.to_string())?;
    for (id, path) in &config.grants {
        let hash = hex::encode(Sha256::digest(path.to_string_lossy().as_bytes()));
        let response = client
            .post(format!(
                "{}/local-executor/grants",
                config.control_plane_url
            ))
            .bearer_auth(&config.device_token)
            .json(&serde_json::json!({
                "id": id,
                "label": path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or("workspace"),
                "path_hash": hash,
                "access": "read_write"
            }))
            .send()
            .await
            .map_err(|err| format!("could not register workspace grant: {err}"))?;
        if !response.status().is_success() {
            return Err(format!(
                "control plane rejected workspace grant with HTTP {}",
                response.status()
            ));
        }
    }
    let mut browsers = HashMap::<(uuid::Uuid, ExecutionTarget), BrowserManager>::new();
    loop {
        let response = client
            .get(format!(
                "{}/local-executor/jobs/next",
                config.control_plane_url
            ))
            .bearer_auth(&config.device_token)
            .send()
            .await;
        let response = match response {
            Ok(response) if response.status() == reqwest::StatusCode::NO_CONTENT => {
                tokio::time::sleep(Duration::from_millis(500)).await;
                continue;
            }
            Ok(response) if response.status().is_success() => response,
            Ok(response) => {
                eprintln!("control plane returned HTTP {}", response.status());
                tokio::time::sleep(Duration::from_secs(2)).await;
                continue;
            }
            Err(error) => {
                eprintln!("control plane unavailable: {error}");
                tokio::time::sleep(Duration::from_secs(2)).await;
                continue;
            }
        };
        let job = match response.json::<LocalExecutorJob>().await {
            Ok(job) => job,
            Err(error) => {
                eprintln!("invalid executor job: {error}");
                continue;
            }
        };
        let result = execute(&config, &job, &mut browsers).await;
        let result_response = client
            .post(format!(
                "{}/local-executor/jobs/{}/result",
                config.control_plane_url, job.id
            ))
            .bearer_auth(&config.device_token)
            .json(&result)
            .send()
            .await;
        match result_response {
            Ok(response) if response.status().is_success() => {}
            Ok(response) => eprintln!("result was rejected with HTTP {}", response.status()),
            Err(error) => eprintln!("could not report result: {error}"),
        }
    }
}

async fn execute(
    config: &Config,
    job: &LocalExecutorJob,
    browsers: &mut HashMap<(uuid::Uuid, ExecutionTarget), BrowserManager>,
) -> LocalExecutorResult {
    if let Err(error) = validate_target(job.permission_mode, job.execution_target) {
        return failed(error.to_string());
    }
    let Some(workspace) = config.grants.get(&job.workspace_grant_id) else {
        return failed("workspace is not granted on this device");
    };
    let (command, timeout_ms) = match &job.operation {
        LocalOperation::Exec {
            command,
            timeout_ms,
        } => (command, timeout_ms),
        LocalOperation::List { path } => {
            return match list_workspace(workspace, path) {
                Ok(stdout) => success(stdout),
                Err(error) => failed(error),
            };
        }
        LocalOperation::Read { path } => {
            return match read_workspace(workspace, path) {
                Ok(stdout) => success(stdout),
                Err(error) => failed(error),
            };
        }
        LocalOperation::Write { path, content } => {
            return match write_workspace(workspace, path, content) {
                Ok(stdout) => success(stdout),
                Err(error) => failed(error),
            };
        }
        LocalOperation::WriteBytes {
            path,
            content_base64,
        } => {
            return match write_workspace_bytes(workspace, path, content_base64) {
                Ok(stdout) => success(stdout),
                Err(error) => failed(error),
            };
        }
        LocalOperation::Browser { request } => {
            let key = (job.workspace_grant_id, job.execution_target);
            if !browsers.contains_key(&key) {
                let manager = match browser_manager(workspace, job.execution_target) {
                    Ok(manager) => manager,
                    Err(error) => return failed(error),
                };
                browsers.insert(key, manager);
            }
            let request: BrowserRequest = match serde_json::from_value(request.clone()) {
                Ok(request) => request,
                Err(error) => return failed(error.to_string()),
            };
            return match browsers
                .get(&key)
                .expect("browser manager was inserted")
                .execute(request)
                .await
            {
                Ok(response) => match serde_json::to_string(&response) {
                    Ok(stdout) => success(stdout),
                    Err(error) => failed(error.to_string()),
                },
                Err(error) => failed(error.to_string()),
            };
        }
    };
    let command = match SandboxCommand::shell(workspace, command) {
        Ok(command) => command,
        Err(error) => return failed(error.to_string()),
    };
    let mut process = if job.execution_target == ExecutionTarget::LocalHost {
        tokio::process::Command::new(&command.program)
    } else {
        match sandbox_plan(workspace, &command) {
            Ok(plan) => {
                let mut process = tokio::process::Command::new(plan.program);
                process.args(plan.args);
                process
            }
            Err(error) => return failed(sandbox_failure(error)),
        }
    };
    if job.execution_target == ExecutionTarget::LocalHost {
        process.args(&command.args).current_dir(&command.cwd);
    }
    process.kill_on_drop(true);
    let timeout = Duration::from_millis(timeout_ms.unwrap_or(60_000).clamp(1, 600_000));
    let output = match tokio::time::timeout(timeout, process.output()).await {
        Ok(Ok(output)) => output,
        Ok(Err(error)) => return failed(error.to_string()),
        Err(_) => return failed("command timed out".to_owned()),
    };
    LocalExecutorResult {
        exit_code: output.status.code(),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        timed_out: false,
    }
}

fn free_debug_port() -> Result<u16, String> {
    std::net::TcpListener::bind(("127.0.0.1", 0))
        .and_then(|listener| listener.local_addr())
        .map(|address| address.port())
        .map_err(|error| format!("could not reserve Chromium debug port: {error}"))
}

fn chromium_binary() -> String {
    let configured = std::env::var("LANTING_CHROMIUM_BIN")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| {
            if cfg!(target_os = "macos") {
                "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome".to_owned()
            } else if cfg!(windows) {
                "chrome.exe".to_owned()
            } else {
                "chromium".to_owned()
            }
        });
    if configured.contains('/') || configured.contains('\\') {
        return std::fs::canonicalize(&configured)
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or(configured);
    }
    if let Some(paths) = std::env::var_os("PATH") {
        for directory in std::env::split_paths(&paths) {
            let candidate = directory.join(&configured);
            if candidate.is_file() {
                return std::fs::canonicalize(&candidate)
                    .map(|path| path.to_string_lossy().into_owned())
                    .unwrap_or_else(|_| candidate.to_string_lossy().into_owned());
            }
        }
    }
    configured
}

fn browser_manager(
    workspace: &std::path::Path,
    target: ExecutionTarget,
) -> Result<BrowserManager, String> {
    if target == ExecutionTarget::LocalHost {
        return Ok(BrowserManager::default());
    }
    let port = free_debug_port()?;
    let user_data = workspace.join(format!(".lanting-browser-{port}"));
    let chromium = chromium_binary();
    let workspace_text = workspace.to_string_lossy();
    let user_data_text = user_data.to_string_lossy().into_owned();
    let (program, args) = {
        #[cfg(target_os = "linux")]
        {
            let mut args = vec![
                "--die-with-parent".to_owned(),
                "--new-session".to_owned(),
                "--unshare-user".to_owned(),
                "--unshare-pid".to_owned(),
                "--unshare-ipc".to_owned(),
                "--unshare-uts".to_owned(),
                "--cap-drop".to_owned(),
                "ALL".to_owned(),
                "--proc".to_owned(),
                "/proc".to_owned(),
                "--dev".to_owned(),
                "/dev".to_owned(),
                "--tmpfs".to_owned(),
                "/tmp".to_owned(),
            ];
            for path in ["/usr", "/bin", "/lib", "/lib64", "/etc"] {
                if std::path::Path::new(path).exists() {
                    args.extend(["--ro-bind".to_owned(), path.to_owned(), path.to_owned()]);
                }
            }
            let chromium_path = std::path::Path::new(&chromium);
            if chromium_path.is_absolute()
                && let Some(directory) = chromium_path.parent()
                && !directory.starts_with("/usr")
                && !directory.starts_with("/bin")
                && !directory.starts_with("/lib")
                && !directory.starts_with("/etc")
            {
                let directory = directory.to_string_lossy().into_owned();
                args.extend(["--ro-bind".to_owned(), directory.clone(), directory]);
            }
            args.extend([
                "--bind".to_owned(),
                workspace_text.into_owned(),
                "/workspace".to_owned(),
                "--chdir".to_owned(),
                "/workspace".to_owned(),
                "--setenv".to_owned(),
                "HOME".to_owned(),
                "/workspace".to_owned(),
                "--setenv".to_owned(),
                "XDG_CONFIG_HOME".to_owned(),
                "/workspace/.config".to_owned(),
                "--setenv".to_owned(),
                "XDG_CACHE_HOME".to_owned(),
                "/workspace/.cache".to_owned(),
                "--".to_owned(),
                chromium,
            ]);
            ("bwrap".to_owned(), args)
        }
        #[cfg(target_os = "macos")]
        {
            let profile = format!(
                "(version 1)\
                 (deny default)\
                 (allow process-exec process-fork)\
                 (allow network*)\
                 (allow mach-lookup sysctl-read)\
                 (allow file-read* (subpath \"/System\") (subpath \"/usr\") \
                    (subpath \"/Library\") (subpath \"/private/tmp\") \
                    (subpath \"{workspace_text}\"))\
                 (allow file-write* (subpath \"{workspace_text}\") \
                    (subpath \"/private/tmp\"))"
            );
            (
                "/usr/bin/sandbox-exec".to_owned(),
                vec!["-p".to_owned(), profile, chromium],
            )
        }
        #[cfg(windows)]
        {
            let helper = std::env::current_exe()
                .map_err(|error| error.to_string())?
                .parent()
                .ok_or_else(|| "executor has no parent directory".to_owned())?
                .join("lanting-sandbox-win.exe");
            if !helper.is_file() {
                return Err("lanting-sandbox-win.exe is not installed".to_owned());
            }
            (
                helper.to_string_lossy().into_owned(),
                vec![
                    "--workspace".to_owned(),
                    workspace_text.into_owned(),
                    "--".to_owned(),
                    chromium,
                ],
            )
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
        {
            return Err("sandboxed Chromium is unsupported on this operating system".to_owned());
        }
    };
    Ok(BrowserManager::with_launch(BrowserLaunch {
        program,
        args,
        port,
        user_data_dir: user_data_text,
    }))
}

fn sandbox_failure(error: SandboxError) -> String {
    format!("sandbox unavailable: {error}")
}

fn failed(message: impl Into<String>) -> LocalExecutorResult {
    LocalExecutorResult {
        exit_code: None,
        stdout: String::new(),
        stderr: message.into(),
        timed_out: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn binary_workspace_writes_stay_inside_the_grant() {
        let workspace = tempfile::tempdir().unwrap();
        write_workspace_bytes(workspace.path(), "assets/data.bin", "AP8Q")
            .expect("write binary file");
        assert_eq!(
            std::fs::read(workspace.path().join("assets/data.bin")).unwrap(),
            vec![0x00, 0xff, 0x10]
        );
        assert!(write_workspace_bytes(workspace.path(), "../escape.bin", "AA==").is_err());
    }
}

fn success(stdout: String) -> LocalExecutorResult {
    LocalExecutorResult {
        exit_code: Some(0),
        stdout,
        stderr: String::new(),
        timed_out: false,
    }
}

fn workspace_path(workspace: &std::path::Path, requested: &str) -> Result<PathBuf, String> {
    let requested = requested.trim().trim_start_matches(['/', '\\']);
    let relative = std::path::Path::new(requested);
    if relative.is_absolute()
        || relative.components().any(|component| {
            matches!(
                component,
                std::path::Component::ParentDir
                    | std::path::Component::RootDir
                    | std::path::Component::Prefix(_)
            )
        })
    {
        return Err("workspace path escapes the granted directory".to_owned());
    }
    Ok(if requested.is_empty() {
        workspace.to_owned()
    } else {
        workspace.join(relative)
    })
}

fn list_workspace(workspace: &std::path::Path, path: &str) -> Result<String, String> {
    let directory = workspace_path(workspace, path)?;
    let mut entries = std::fs::read_dir(&directory)
        .map_err(|error| error.to_string())?
        .filter_map(Result::ok)
        .map(|entry| {
            let metadata = entry.metadata().ok();
            serde_json::json!({
                "name": entry.file_name().to_string_lossy(),
                "kind": if metadata.as_ref().is_some_and(|value| value.is_dir()) {
                    "directory"
                } else if metadata.as_ref().is_some_and(|value| value.is_file()) {
                    "file"
                } else {
                    "other"
                },
                "size": metadata.map(|value| value.len()).unwrap_or(0),
            })
        })
        .collect::<Vec<_>>();
    entries.sort_by(|left, right| {
        left["name"]
            .as_str()
            .unwrap_or_default()
            .cmp(right["name"].as_str().unwrap_or_default())
    });
    serde_json::to_string(&serde_json::json!({"path": path, "entries": entries}))
        .map_err(|error| error.to_string())
}

fn read_workspace(workspace: &std::path::Path, path: &str) -> Result<String, String> {
    let file = workspace_path(workspace, path)?;
    let bytes = std::fs::read(&file).map_err(|error| error.to_string())?;
    serde_json::to_string(&serde_json::json!({
        "path": path,
        "content": String::from_utf8_lossy(&bytes),
        "size": bytes.len(),
    }))
    .map_err(|error| error.to_string())
}

fn write_workspace(
    workspace: &std::path::Path,
    path: &str,
    content: &str,
) -> Result<String, String> {
    let file = workspace_path(workspace, path)?;
    if let Some(parent) = file.parent() {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    std::fs::write(file, content.as_bytes()).map_err(|error| error.to_string())?;
    Ok(String::new())
}

fn write_workspace_bytes(
    workspace: &std::path::Path,
    path: &str,
    content_base64: &str,
) -> Result<String, String> {
    use base64::Engine as _;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(content_base64)
        .map_err(|error| error.to_string())?;
    let file = workspace_path(workspace, path)?;
    if let Some(parent) = file.parent() {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    std::fs::write(file, bytes).map_err(|error| error.to_string())?;
    Ok(String::new())
}
