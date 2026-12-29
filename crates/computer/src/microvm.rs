//! Firecracker microVM runtime for stronger isolation than runc containers.
//!
//! This implementation launches one Firecracker process per computer with a
//! generated JSON config, no network interfaces, explicit vCPU/memory limits,
//! and a per-computer workspace directory retained across stop/start cycles.
//! Host-level networking, kernel/rootfs provisioning and snapshot policy remain
//! deployment responsibilities.

#[cfg(test)]
use std::collections::BTreeMap;
use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Mutex;

use async_trait::async_trait;
use lanting_store::ComputerState;
use tokio::process::{Child, Command};

use crate::error::ComputerError;
use crate::runtime::{ComputerRuntime, Handle, Spec};

/// Environment variable selecting the runtime (`docker` or `microvm`).
pub const ENV_RUNTIME: &str = "LANTING_COMPUTER_RUNTIME";
/// Environment variable holding the Firecracker binary.
pub const ENV_FIRECRACKER_BIN: &str = "LANTING_FIRECRACKER_BIN";
/// Environment variable holding the guest kernel image.
pub const ENV_FIRECRACKER_KERNEL: &str = "LANTING_FIRECRACKER_KERNEL";
/// Environment variable holding the guest rootfs image.
pub const ENV_FIRECRACKER_ROOTFS: &str = "LANTING_FIRECRACKER_ROOTFS";
/// Environment variable holding the persistent VM workspace root.
pub const ENV_FIRECRACKER_WORKDIR: &str = "LANTING_FIRECRACKER_WORKDIR";
/// Environment variable overriding the sparse workspace disk size.
pub const ENV_FIRECRACKER_WORKSPACE_MB: &str = "LANTING_FIRECRACKER_WORKSPACE_MB";

/// Firecracker runtime configuration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FirecrackerConfig {
    /// Firecracker executable.
    pub binary: String,
    /// Linux kernel image.
    pub kernel: String,
    /// Root filesystem image.
    pub rootfs: String,
    /// Root directory for per-computer workspace and config files.
    pub workdir: PathBuf,
    /// Sparse ext4 workspace image size.
    pub workspace_size_mb: u64,
}

impl FirecrackerConfig {
    /// Reads the Firecracker environment variables.
    pub fn from_env() -> Self {
        let var = |key: &str, default: &str| {
            std::env::var(key)
                .ok()
                .map(|value| value.trim().to_owned())
                .filter(|value| !value.is_empty())
                .unwrap_or_else(|| default.to_owned())
        };
        Self {
            binary: var(ENV_FIRECRACKER_BIN, "firecracker"),
            kernel: var(ENV_FIRECRACKER_KERNEL, "/var/lib/lanting/vmlinux"),
            rootfs: var(ENV_FIRECRACKER_ROOTFS, "/var/lib/lanting/rootfs.ext4"),
            workdir: PathBuf::from(var(ENV_FIRECRACKER_WORKDIR, "/var/lib/lanting/vms")),
            workspace_size_mb: var(ENV_FIRECRACKER_WORKSPACE_MB, "1024")
                .parse()
                .ok()
                .filter(|value| *value >= 64)
                .unwrap_or(1_024),
        }
    }

    /// Builds the Firecracker JSON config for one computer.
    pub fn config_json(&self, spec: &Spec) -> Result<String, ComputerError> {
        let workspace = self.workdir.join(&spec.id);
        serde_json::to_string_pretty(&serde_json::json!({
            "boot-source": {
                "kernel_image_path": self.kernel,
                "boot_args": "console=ttyS0 reboot=k panic=1 pci=off"
            },
            "drives": [{
                "drive_id": "rootfs",
                "path_on_host": self.rootfs,
                "is_root_device": true,
                "is_read_only": true
            }, {
                "drive_id": "workspace",
                "path_on_host": workspace.join("workspace.ext4"),
                "is_root_device": false,
                "is_read_only": false
            }],
            "machine-config": {
                "vcpu_count": spec.cpu_limit,
                "mem_size_mib": spec.memory_mb,
                "smt": false
            },
            "network-interfaces": [],
            "metrics": {"metrics_path": workspace.join("metrics.json")}
        }))
        .map_err(|err| ComputerError::Runtime(err.to_string()))
    }
}

/// Firecracker-backed [`ComputerRuntime`].
pub struct FirecrackerRuntime {
    config: FirecrackerConfig,
    children: Mutex<HashMap<String, Child>>,
}

impl FirecrackerRuntime {
    /// Builds a runtime from explicit configuration.
    pub fn new(config: FirecrackerConfig) -> Self {
        Self {
            config,
            children: Mutex::new(HashMap::new()),
        }
    }

    /// Reads configuration from the environment.
    pub fn from_env() -> Self {
        Self::new(FirecrackerConfig::from_env())
    }

    fn vm_dir(&self, id: &str) -> PathBuf {
        self.config.workdir.join(id)
    }
}

#[async_trait]
impl ComputerRuntime for FirecrackerRuntime {
    async fn start(&self, spec: &Spec) -> Result<Handle, ComputerError> {
        if spec.cpu_limit <= 0 || spec.memory_mb <= 0 {
            return Err(ComputerError::InvalidSpec(
                "microVM CPU and memory must be positive".to_owned(),
            ));
        }
        if !spec.env_vars.is_empty() {
            return Err(ComputerError::Runtime(
                "non-secret environment variables are not supported by the microVM runtime"
                    .to_owned(),
            ));
        }
        if !spec.allowed_hosts.is_empty() {
            return Err(ComputerError::Runtime(
                "per-environment egress allowlists are not supported by the microVM runtime"
                    .to_owned(),
            ));
        }
        if !spec.network_secrets.is_empty() {
            return Err(ComputerError::Runtime(
                "network credential brokering is not supported by the microVM runtime".to_owned(),
            ));
        }
        if spec.vpn_config.is_some() {
            return Err(ComputerError::Runtime(
                "VPN egress sidecars are not supported by the microVM runtime".to_owned(),
            ));
        }
        let directory = self.vm_dir(&spec.id);
        tokio::fs::create_dir_all(&directory)
            .await
            .map_err(|err| ComputerError::Runtime(err.to_string()))?;
        let config_path = directory.join("firecracker.json");
        tokio::fs::write(&config_path, self.config.config_json(spec)?)
            .await
            .map_err(|err| ComputerError::Runtime(err.to_string()))?;
        let workspace_image = directory.join("workspace.ext4");
        if !workspace_image.exists() {
            let size = format!("{}M", self.config.workspace_size_mb);
            let status = Command::new("truncate")
                .args(["-s", &size])
                .arg(&workspace_image)
                .status()
                .await
                .map_err(|err| ComputerError::Runtime(err.to_string()))?;
            if !status.success() {
                return Err(ComputerError::Runtime(
                    "could not allocate the sparse workspace image".to_owned(),
                ));
            }
            let status = Command::new("mkfs.ext4")
                .args(["-F", "-q"])
                .arg(&workspace_image)
                .status()
                .await
                .map_err(|err| ComputerError::Runtime(err.to_string()))?;
            if !status.success() {
                return Err(ComputerError::Runtime(
                    "could not format the workspace ext4 image".to_owned(),
                ));
            }
        }
        let child = Command::new(&self.config.binary)
            .arg("--config-file")
            .arg(&config_path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|err| {
                ComputerError::Runtime(format!(
                    "could not start Firecracker ({}): {err}",
                    self.config.binary
                ))
            })?;
        self.children
            .lock()
            .map_err(|_| ComputerError::Runtime("microVM process lock poisoned".to_owned()))?
            .insert(spec.id.clone(), child);
        Ok(Handle::new(spec.id.clone()))
    }

    async fn stop(&self, handle: &Handle, keep_volume: bool) -> Result<(), ComputerError> {
        let child = self
            .children
            .lock()
            .map_err(|_| ComputerError::Runtime("microVM process lock poisoned".to_owned()))?
            .remove(handle.as_str());
        if let Some(mut child) = child {
            let _ = child.kill().await;
        }
        let directory = self.vm_dir(handle.as_str());
        if keep_volume {
            let _ = tokio::fs::remove_file(directory.join("firecracker.json")).await;
        } else if directory.exists() {
            tokio::fs::remove_dir_all(&directory)
                .await
                .map_err(|err| ComputerError::Runtime(err.to_string()))?;
        }
        Ok(())
    }

    async fn status(&self, handle: &Handle) -> Result<ComputerState, ComputerError> {
        let mut children = self
            .children
            .lock()
            .map_err(|_| ComputerError::Runtime("microVM process lock poisoned".to_owned()))?;
        let Some(child) = children.get_mut(handle.as_str()) else {
            return Ok(ComputerState::Suspended);
        };
        match child.try_wait() {
            Ok(Some(_)) => Ok(ComputerState::Suspended),
            Ok(None) => Ok(ComputerState::Ready),
            Err(err) => Err(ComputerError::Runtime(err.to_string())),
        }
    }
}

/// Selects the configured runtime, defaulting to Docker for development.
pub fn runtime_from_env() -> std::sync::Arc<dyn ComputerRuntime> {
    match std::env::var(ENV_RUNTIME)
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "microvm" | "firecracker" => std::sync::Arc::new(FirecrackerRuntime::from_env()),
        _ => std::sync::Arc::new(crate::DockerRuntime::connect()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_config_has_resource_limits_and_no_network() {
        let config = FirecrackerConfig {
            binary: "firecracker".to_owned(),
            kernel: "/var/lib/lanting/vmlinux".to_owned(),
            rootfs: "/var/lib/lanting/rootfs.ext4".to_owned(),
            workdir: PathBuf::from("/var/lib/lanting/vms"),
            workspace_size_mb: 1_024,
        };
        let json = config
            .config_json(&Spec {
                tenant_id: lanting_types::TenantId::new(uuid::Uuid::from_u128(1)),
                id: "computer-1".to_owned(),
                name: "demo".to_owned(),
                image: "ignored".to_owned(),
                cpu_limit: 2,
                memory_mb: 1024,
                volume_key: "vol-1".to_owned(),
                env_vars: BTreeMap::new(),
                allowed_hosts: Vec::new(),
                network_secrets: Vec::new(),
                vpn_config: None,
            })
            .unwrap();
        let value: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(value["machine-config"]["vcpu_count"], 2);
        assert_eq!(value["machine-config"]["mem_size_mib"], 1024);
        assert_eq!(value["network-interfaces"].as_array().unwrap().len(), 0);
        assert_eq!(value["drives"][0]["is_read_only"], true);
    }
}
