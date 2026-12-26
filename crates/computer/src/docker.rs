//! Production [`ComputerRuntime`] backed by the Docker daemon (bollard).
//!
//! The container is created with the security baseline the image documents
//! (`images/computer/Dockerfile`):
//!
//! * **non root**: `user = "1000:1000"`, the `lanting` user of the image;
//! * **read only rootfs**: `readonly_rootfs = true`, only `/workspace` (the
//!   persistent volume) and a small `/tmp` tmpfs are writable;
//! * **no network**: `network_mode = "none"`. Egress does not go through a
//!   container network at all: the orchestration layer injects an allowlist
//!   egress proxy (a sidecar / unix socket mount) and the container only ever
//!   sees that proxy. `--network none` keeps a generated command from dialing
//!   arbitrary hosts directly;
//! * **cgroup limits**: `nano_cpus` and `memory` come from the [`Spec`],
//!   `pids_limit` is capped so a fork bomb cannot take the host down;
//! * **no privilege escalation**: all capabilities dropped plus
//!   `no-new-privileges`.
//!
//! This module only compiles against bollard; it is never exercised by the
//! unit tests (there is no Docker daemon in the test environment). The
//! lifecycle tests drive [`MemoryRuntime`](crate::MemoryRuntime) instead.
//!
//! Note that a container is **not** a security boundary for model generated
//! code: it raises the bar, but the real isolation is the microVM swap planned
//! for M7 (see `docs/adr/0010-remote-computer.md`).

use std::collections::HashMap;

use async_trait::async_trait;
use bollard::Docker;
use bollard::errors::Error as BollardError;
use bollard::models::{ContainerCreateBody, ContainerStateStatusEnum, HostConfig};
use bollard::query_parameters::{
    CreateContainerOptionsBuilder, InspectContainerOptions, RemoveContainerOptionsBuilder,
    StartContainerOptions, StopContainerOptionsBuilder,
};
use lanting_store::ComputerState;

use crate::error::ComputerError;
use crate::runtime::{ComputerRuntime, Handle, Spec};

/// Size of the writable `/tmp` tmpfs inside the container (64 MiB).
const TMPFS_SIZE: &str = "rw,noexec,nosuid,size=64m";
/// Maximum number of processes inside one computer.
const PIDS_LIMIT: i64 = 256;
/// How long Docker waits for the container to exit before killing it.
const STOP_TIMEOUT_SECONDS: i32 = 5;
/// Container user: the `lanting` user baked into `images/computer/Dockerfile`.
const CONTAINER_USER: &str = "1000:1000";
/// Working directory mounted from the persistent workspace volume.
const WORKSPACE_DIR: &str = "/workspace";

fn is_missing_or_already_stopped(err: &BollardError) -> bool {
    matches!(
        err,
        BollardError::DockerResponseServerError {
            status_code: 304 | 404,
            ..
        }
    )
}

/// [`ComputerRuntime`] that drives the local Docker daemon.
///
/// Construction never fails: when the daemon socket cannot be configured the
/// error is kept and every runtime call reports it, so a gateway without
/// Docker still starts and answers `POST /computers` with a runtime error
/// instead of crashing at boot.
pub struct DockerRuntime {
    docker: Option<Docker>,
    connect_error: Option<String>,
    egress_network: Option<String>,
}

impl DockerRuntime {
    /// Connects to the local Docker daemon (unix socket / named pipe).
    pub fn connect() -> Self {
        match Docker::connect_with_local_defaults() {
            Ok(docker) => Self {
                docker: Some(docker),
                connect_error: None,
                egress_network: std::env::var("LANTING_COMPUTER_EGRESS_NETWORK")
                    .ok()
                    .map(|value| value.trim().to_owned())
                    .filter(|value| !value.is_empty()),
            },
            Err(err) => {
                tracing::warn!(error = %err, "could not configure the Docker client");
                Self {
                    docker: None,
                    connect_error: Some(err.to_string()),
                    egress_network: None,
                }
            }
        }
    }

    fn docker(&self) -> Result<&Docker, ComputerError> {
        self.docker.as_ref().ok_or_else(|| {
            ComputerError::Runtime(format!(
                "docker runtime is unavailable: {}",
                self.connect_error.as_deref().unwrap_or("no client")
            ))
        })
    }
}

/// Builds the container body for `spec`.
///
/// Kept as a pure function so the security baseline can be reviewed (and
/// asserted in a unit test that needs no daemon).
pub(crate) fn container_body(spec: &Spec, egress_network: Option<&str>) -> ContainerCreateBody {
    let mut labels = HashMap::new();
    labels.insert("lanting.computer.id".to_owned(), spec.id.clone());
    labels.insert("lanting.computer.name".to_owned(), spec.name.clone());

    let host_config = HostConfig {
        // Non root: the image ships a `lanting` user at uid/gid 1000.
        readonly_rootfs: Some(true),
        // Default: no network interface at all. A deployment may attach the
        // container only to an internal Docker network whose sole other member
        // is the audited egress proxy; that proxy holds the real credentials.
        network_mode: Some(egress_network.unwrap_or("none").to_owned()),
        memory: Some(i64::from(spec.memory_mb) * 1024 * 1024),
        nano_cpus: Some(i64::from(spec.cpu_limit) * 1_000_000_000),
        pids_limit: Some(PIDS_LIMIT),
        cap_drop: Some(vec!["ALL".to_owned()]),
        security_opt: Some(vec!["no-new-privileges".to_owned()]),
        // The persistent workspace volume survives a delete.
        binds: Some(vec![format!("{}:{WORKSPACE_DIR}", spec.volume_key)]),
        tmpfs: Some(HashMap::from([("/tmp".to_owned(), TMPFS_SIZE.to_owned())])),
        ..Default::default()
    };

    ContainerCreateBody {
        image: Some(spec.image.clone()),
        user: Some(CONTAINER_USER.to_owned()),
        working_dir: Some(WORKSPACE_DIR.to_owned()),
        labels: Some(labels),
        env: Some(vec![
            "HTTP_PROXY=http://lanting-egress:3128".to_owned(),
            "HTTPS_PROXY=http://lanting-egress:3128".to_owned(),
            "NO_PROXY=127.0.0.1,localhost".to_owned(),
            "LANTING_SECRET_PLACEHOLDER=placeholder:provider-key".to_owned(),
        ]),
        host_config: Some(host_config),
        ..Default::default()
    }
}

#[async_trait]
impl ComputerRuntime for DockerRuntime {
    async fn start(&self, spec: &Spec) -> Result<Handle, ComputerError> {
        let docker = self.docker()?;
        let options = CreateContainerOptionsBuilder::new().name(&spec.id).build();

        docker
            .create_container(
                Some(options),
                container_body(spec, self.egress_network.as_deref()),
            )
            .await
            .map_err(|err| ComputerError::Runtime(format!("create container failed: {err}")))?;

        if let Err(err) = docker
            .start_container(&spec.id, None::<StartContainerOptions>)
            .await
        {
            // The container was created above; remove the half-started
            // container while keeping the workspace volume for retries.
            let cleanup = RemoveContainerOptionsBuilder::new()
                .force(true)
                .v(false)
                .build();
            let _ = docker.remove_container(&spec.id, Some(cleanup)).await;
            return Err(ComputerError::Runtime(format!(
                "start container failed: {err}"
            )));
        }

        Ok(Handle::new(spec.id.clone()))
    }

    async fn stop(&self, handle: &Handle, keep_volume: bool) -> Result<(), ComputerError> {
        let docker = self.docker()?;
        let options = StopContainerOptionsBuilder::new()
            .t(STOP_TIMEOUT_SECONDS)
            .build();
        if let Err(err) = docker.stop_container(handle.as_str(), Some(options)).await
            && !is_missing_or_already_stopped(&err)
        {
            return Err(ComputerError::Runtime(format!(
                "stop container failed: {err}"
            )));
        }

        // `v = !keep_volume`: deleting a computer keeps the workspace volume,
        // so the anonymous volumes are only removed on an explicit hard stop.
        let options = RemoveContainerOptionsBuilder::new()
            .force(true)
            .v(!keep_volume)
            .build();
        if let Err(err) = docker
            .remove_container(handle.as_str(), Some(options))
            .await
            && !is_missing_or_already_stopped(&err)
        {
            return Err(ComputerError::Runtime(format!(
                "remove container failed: {err}"
            )));
        }

        Ok(())
    }

    async fn status(&self, handle: &Handle) -> Result<ComputerState, ComputerError> {
        let docker = self.docker()?;
        let info = docker
            .inspect_container(handle.as_str(), None::<InspectContainerOptions>)
            .await
            .map_err(|err| ComputerError::Runtime(format!("inspect container failed: {err}")))?;

        let status = info.state.and_then(|state| state.status);
        Ok(match status {
            Some(ContainerStateStatusEnum::RUNNING) => ComputerState::Ready,
            Some(ContainerStateStatusEnum::EXITED)
            | Some(ContainerStateStatusEnum::DEAD)
            | Some(ContainerStateStatusEnum::STOPPED) => ComputerState::Suspended,
            Some(ContainerStateStatusEnum::CREATED)
            | Some(ContainerStateStatusEnum::PAUSED)
            | Some(ContainerStateStatusEnum::RESTARTING)
            | Some(ContainerStateStatusEnum::REMOVING)
            | Some(ContainerStateStatusEnum::STOPPING) => ComputerState::Provisioning,
            _ => ComputerState::Provisioning,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec() -> Spec {
        Spec {
            id: "computer-1".to_owned(),
            name: "demo".to_owned(),
            image: "lanting-computer:dev".to_owned(),
            cpu_limit: 2,
            memory_mb: 1024,
            volume_key: "vol-1".to_owned(),
        }
    }

    #[test]
    fn missing_and_already_stopped_statuses_are_treated_as_idempotent() {
        let error = |status_code| BollardError::DockerResponseServerError {
            status_code,
            message: String::new(),
        };
        assert!(is_missing_or_already_stopped(&error(304)));
        assert!(is_missing_or_already_stopped(&error(404)));
        assert!(!is_missing_or_already_stopped(&error(500)));
    }

    #[test]
    fn the_container_body_applies_the_security_baseline() {
        let body = container_body(&spec(), None);
        let env = body.env.clone();
        let host = body.host_config.expect("host config must be set");

        assert_eq!(body.image.as_deref(), Some("lanting-computer:dev"));
        assert_eq!(body.user.as_deref(), Some("1000:1000"));
        assert_eq!(body.working_dir.as_deref(), Some("/workspace"));
        assert_eq!(host.readonly_rootfs, Some(true));
        assert_eq!(host.network_mode.as_deref(), Some("none"));
        assert_eq!(host.memory, Some(1024 * 1024 * 1024));
        assert_eq!(host.nano_cpus, Some(2_000_000_000));
        assert!(env.is_some_and(|env| env.iter().any(|item| item.starts_with("HTTP_PROXY="))));
        let proxied = container_body(&spec(), Some("lanting-internal"));
        assert_eq!(
            proxied
                .host_config
                .and_then(|host| host.network_mode)
                .as_deref(),
            Some("lanting-internal")
        );
        assert_eq!(host.pids_limit, Some(PIDS_LIMIT));
        assert_eq!(host.cap_drop, Some(vec!["ALL".to_owned()]));
        assert_eq!(
            host.security_opt,
            Some(vec!["no-new-privileges".to_owned()])
        );
        assert_eq!(host.binds, Some(vec!["vol-1:/workspace".to_owned()]));
    }
}
