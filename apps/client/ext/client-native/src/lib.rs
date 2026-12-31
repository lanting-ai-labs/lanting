//! Thin native bridge for OS credential storage.
//!
//! Desktop builds use the platform credential store through `keyring`:
//! Keychain Services on macOS, Credential Manager on Windows and Secret
//! Service on Linux. WebAssembly, iOS and Android builds return an explicit
//! unavailable error; the TypeScript vault owns the platform fallback.

use nsh_core::prelude::*;

#[native_module("client-native")]
fn native(registry: &mut Registry) {
    registry.module::<Keychain>();
    registry.module::<Loopback>();
    registry.module::<ClientConfig>();
    registry.module::<LocalWorkspace>();
}

/// Per-user Lanting client configuration file.
///
/// The file lives in the product's own configuration directory (`~/.config/lanting`
/// on Linux, `Library/Application Support/lanting` on macOS and
/// `%APPDATA%\lanting` on Windows) and is never shared with other clients.
#[module]
pub struct ClientConfig;

#[module]
impl ClientConfig {
    /// Absolute path of `client.json`.
    pub fn path() -> Result<String, String> {
        platform::config_path().map(|path| path.to_string_lossy().into_owned())
    }

    /// Reads the raw JSON configuration, or `null` when it does not exist yet.
    pub fn read() -> Result<Option<String>, String> {
        let path = platform::config_path()?;
        match std::fs::read_to_string(&path) {
            Ok(contents) => Ok(Some(contents)),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(err) => Err(err.to_string()),
        }
    }

    /// Writes the raw JSON configuration and returns its path.
    pub fn write(contents: String) -> Result<String, String> {
        let path = platform::config_path()?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|err| err.to_string())?;
            platform::restrict_dir(parent)?;
        }
        platform::write_file(&path, contents.as_bytes())?;
        Ok(path.to_string_lossy().into_owned())
    }
}

/// Native project-folder picker.
#[module]
pub struct LocalWorkspace;

#[module]
impl LocalWorkspace {
    /// Opens the system folder picker and returns the absolute path, or null.
    pub fn pick_folder() -> Result<Option<String>, String> {
        platform::pick_folder()
    }
}

/// OS-backed credential storage.
#[module]
pub struct Keychain;

#[module]
impl Keychain {
    /// Reads a secret, or `null` when the entry does not exist.
    pub fn get(service: String, account: String) -> Result<Option<String>, String> {
        platform::get(&service, &account)
    }

    /// Writes or replaces a secret in the OS credential store.
    pub fn set(service: String, account: String, secret: String) -> Result<(), String> {
        platform::set(&service, &account, &secret)
    }

    /// Deletes a secret; returns `false` when it did not exist.
    pub fn delete(service: String, account: String) -> Result<bool, String> {
        platform::delete(&service, &account)
    }
}

struct PendingLoopback {
    receiver: std::sync::mpsc::Receiver<String>,
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

static LOOPBACK: std::sync::OnceLock<std::sync::Mutex<Option<PendingLoopback>>> =
    std::sync::OnceLock::new();

fn loopback_slot() -> &'static std::sync::Mutex<Option<PendingLoopback>> {
    LOOPBACK.get_or_init(|| std::sync::Mutex::new(None))
}

/// One-shot loopback OAuth callback listener (RFC 8252 section 7.3).
#[module]
pub struct Loopback;

#[module]
impl Loopback {
    /// Binds `127.0.0.1:0` and returns the assigned port.
    pub fn start() -> Result<u32, String> {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::{Arc, mpsc};
        use std::time::{Duration, Instant};

        let listener = TcpListener::bind(("127.0.0.1", 0)).map_err(|err| err.to_string())?;
        let port = listener.local_addr().map_err(|err| err.to_string())?.port();
        listener
            .set_nonblocking(true)
            .map_err(|err| err.to_string())?;
        let (sender, receiver) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = cancel.clone();
        std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(300);
            while Instant::now() < deadline && !worker_cancel.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _peer)) => {
                        let mut request = [0u8; 16 * 1024];
                        let read = stream.read(&mut request).unwrap_or(0);
                        let first = String::from_utf8_lossy(&request[..read]);
                        let target = first
                            .lines()
                            .next()
                            .and_then(|line| line.split_whitespace().nth(1))
                            .unwrap_or("/callback");
                        let body = "<!doctype html><meta charset=utf-8><title>lanting</title><p>Login complete. You can close this window.</p>";
                        let response = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\n\r\n{}",
                            body.len(),
                            body
                        );
                        let _ = stream.write_all(response.as_bytes());
                        let _ = sender.send(format!("http://127.0.0.1:{port}{target}"));
                        return;
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(25));
                    }
                    Err(_) => return,
                }
            }
        });
        *loopback_slot().lock().map_err(|_| "loopback lock poisoned".to_owned())? =
            Some(PendingLoopback { receiver, cancel });
        Ok(u32::from(port))
    }

    /// Returns the callback URL once, or `null` while it has not arrived.
    pub fn poll() -> Result<Option<String>, String> {
        let slot = loopback_slot()
            .lock()
            .map_err(|_| "loopback lock poisoned".to_owned())?;
        let Some(pending) = slot.as_ref() else {
            return Ok(None);
        };
        Ok(pending.receiver.try_recv().ok())
    }

    /// Stops a pending listener.
    pub fn cancel() -> Result<(), String> {
        if let Some(pending) = loopback_slot()
            .lock()
            .map_err(|_| "loopback lock poisoned".to_owned())?
            .take()
        {
            pending
                .cancel
                .store(true, std::sync::atomic::Ordering::Relaxed);
        }
        Ok(())
    }
}

#[cfg(all(
    any(target_os = "macos", target_os = "windows", target_os = "linux"),
    not(target_arch = "wasm32")
))]
mod platform {
    use keyring::{Entry, Error};
    use std::path::PathBuf;
    use std::process::Command;

    pub fn config_path() -> Result<PathBuf, String> {
        if let Ok(dir) = std::env::var("LANTING_CONFIG_DIR") {
            let trimmed = dir.trim();
            if !trimmed.is_empty() {
                return Ok(PathBuf::from(trimmed).join("client.json"));
            }
        }
        let home = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .ok_or("HOME is not set")?;
        let base = if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
            PathBuf::from(xdg)
        } else {
            #[cfg(target_os = "macos")]
            {
                PathBuf::from(&home).join("Library/Application Support")
            }
            #[cfg(target_os = "windows")]
            {
                std::env::var_os("APPDATA")
                    .map(PathBuf::from)
                    .unwrap_or_else(|| PathBuf::from(&home).join("AppData/Roaming"))
            }
            #[cfg(not(any(target_os = "macos", target_os = "windows")))]
            {
                PathBuf::from(&home).join(".config")
            }
        };
        Ok(base.join("lanting").join("client.json"))
    }

    pub fn restrict_dir(path: &std::path::Path) -> Result<(), String> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))
                .map_err(|err| err.to_string())?;
        }
        let _ = path;
        Ok(())
    }

    pub fn write_file(path: &std::path::Path, bytes: &[u8]) -> Result<(), String> {
        use std::io::Write;
        let mut options = std::fs::OpenOptions::new();
        options.create(true).truncate(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(path).map_err(|err| err.to_string())?;
        file.write_all(bytes).map_err(|err| err.to_string())?;
        file.flush().map_err(|err| err.to_string())
    }

    pub fn get(service: &str, account: &str) -> Result<Option<String>, String> {
        let entry = Entry::new(service, account).map_err(|err| err.to_string())?;
        match entry.get_password() {
            Ok(secret) => Ok(Some(secret)),
            Err(Error::NoEntry) => Ok(None),
            Err(err) => Err(err.to_string()),
        }
    }

    pub fn set(service: &str, account: &str, secret: &str) -> Result<(), String> {
        Entry::new(service, account)
            .map_err(|err| err.to_string())?
            .set_password(secret)
            .map_err(|err| err.to_string())
    }

    pub fn delete(service: &str, account: &str) -> Result<bool, String> {
        let entry = Entry::new(service, account).map_err(|err| err.to_string())?;
        match entry.delete_credential() {
            Ok(()) => Ok(true),
            Err(Error::NoEntry) => Ok(false),
            Err(err) => Err(err.to_string()),
        }
    }

    pub fn pick_folder() -> Result<Option<String>, String> {
        #[cfg(target_os = "macos")]
        {
            let output = Command::new("osascript")
                .args([
                    "-e",
                    "POSIX path of (choose folder with prompt \"Select project folder\")",
                ])
                .output()
                .map_err(|err| err.to_string())?;
            return parse_folder_output(output, true);
        }
        #[cfg(target_os = "windows")]
        {
            let script = "Add-Type -AssemblyName System.Windows.Forms; $d = New-Object System.Windows.Forms.FolderBrowserDialog; if ($d.ShowDialog() -eq 'OK') { [Console]::Out.Write($d.SelectedPath) }";
            let output = Command::new("powershell")
                .args(["-NoProfile", "-STA", "-Command", script])
                .output()
                .map_err(|err| err.to_string())?;
            return parse_folder_output(output, false);
        }
        #[cfg(target_os = "linux")]
        {
            let attempts = [
                (
                    "zenity",
                    vec!["--file-selection", "--directory", "--title=Select project folder"],
                ),
                (
                    "kdialog",
                    vec!["--getexistingdirectory", ".", "Select project folder"],
                ),
            ];
            let mut missing = true;
            for (program, args) in attempts {
                match Command::new(program).args(args).output() {
                    Ok(output) => {
                        missing = false;
                        let parsed = parse_folder_output(output, false)?;
                        if parsed.is_some() {
                            return Ok(parsed);
                        }
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
                    Err(err) => return Err(err.to_string()),
                }
            }
            if missing {
                return Err(
                    "no native folder picker is installed; enter the path manually".to_owned(),
                );
            }
            return Ok(None);
        }
        #[allow(unreachable_code)]
        Ok(None)
    }

    fn parse_folder_output(
        output: std::process::Output,
        apple_script: bool,
    ) -> Result<Option<String>, String> {
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            if stderr.contains("-128") || stderr.to_ascii_lowercase().contains("cancel") {
                return Ok(None);
            }
            return Err(if stderr.trim().is_empty() {
                "folder picker failed".to_owned()
            } else {
                stderr.trim().to_owned()
            });
        }
        let mut value = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        if apple_script && value.len() > 1 {
            value = value.trim_end_matches('/').to_owned();
        }
        Ok((!value.is_empty()).then_some(value))
    }
}

#[cfg(not(all(
    any(target_os = "macos", target_os = "windows", target_os = "linux"),
    not(target_arch = "wasm32")
)))]
mod platform {
    use std::path::{Path, PathBuf};

    pub fn config_path() -> Result<PathBuf, String> {
        Err("client config file is unavailable on this platform".to_owned())
    }

    pub fn restrict_dir(_path: &Path) -> Result<(), String> {
        Ok(())
    }

    pub fn write_file(_path: &Path, _bytes: &[u8]) -> Result<(), String> {
        Err("client config file is unavailable on this platform".to_owned())
    }

    pub fn get(_service: &str, _account: &str) -> Result<Option<String>, String> {
        Err("OS credential store is unavailable on this platform".to_owned())
    }

    pub fn set(_service: &str, _account: &str, _secret: &str) -> Result<(), String> {
        Err("OS credential store is unavailable on this platform".to_owned())
    }

    pub fn delete(_service: &str, _account: &str) -> Result<bool, String> {
        Err("OS credential store is unavailable on this platform".to_owned())
    }

    pub fn pick_folder() -> Result<Option<String>, String> {
        Err("the native folder picker is unavailable on this platform".to_owned())
    }
}
