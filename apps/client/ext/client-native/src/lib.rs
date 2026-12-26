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
}

#[cfg(not(all(
    any(target_os = "macos", target_os = "windows", target_os = "linux"),
    not(target_arch = "wasm32")
)))]
mod platform {
    pub fn get(_service: &str, _account: &str) -> Result<Option<String>, String> {
        Err("OS credential store is unavailable on this platform".to_owned())
    }

    pub fn set(_service: &str, _account: &str, _secret: &str) -> Result<(), String> {
        Err("OS credential store is unavailable on this platform".to_owned())
    }

    pub fn delete(_service: &str, _account: &str) -> Result<bool, String> {
        Err("OS credential store is unavailable on this platform".to_owned())
    }
}
