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

#[cfg(test)]
use std::collections::BTreeMap;
use std::collections::HashMap;
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use bollard::Docker;
use bollard::errors::Error as BollardError;
use bollard::models::{
    ContainerCreateBody, ContainerStateStatusEnum, DeviceMapping, HostConfig, NetworkConnectRequest,
};
use bollard::query_parameters::{
    CreateContainerOptionsBuilder, InspectContainerOptions, RemoveContainerOptionsBuilder,
    StartContainerOptions, StopContainerOptionsBuilder,
};
use hmac::{Hmac, Mac};
use lanting_store::ComputerState;
use serde::Serialize;
use sha2::Sha256;
use tokio::time::sleep;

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
const ENV_EGRESS_NETWORK: &str = "LANTING_COMPUTER_EGRESS_NETWORK";
const ENV_EGRESS_PROXY_URL: &str = "LANTING_COMPUTER_EGRESS_PROXY_URL";
const ENV_EGRESS_POLICY_SECRET: &str = "LANTING_EGRESS_POLICY_SECRET";
const DEFAULT_EGRESS_PROXY_URL: &str = "http://lanting-egress:3128";
const ENV_VPN_IMAGE: &str = "LANTING_COMPUTER_VPN_IMAGE";
const ENV_CREDENTIAL_BROKER_URL: &str = "LANTING_CREDENTIAL_BROKER_URL";
const DEFAULT_CREDENTIAL_BROKER_URL: &str = "http://server:8080/internal/egress/credentials";
const MIN_POLICY_SECRET_BYTES: usize = 32;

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
    egress_proxy_url: String,
    egress_policy_secret: Option<Vec<u8>>,
    vpn_image: Option<String>,
    credential_broker_url: String,
}

impl DockerRuntime {
    /// Connects to the local Docker daemon (unix socket / named pipe).
    pub fn connect() -> Self {
        match Docker::connect_with_local_defaults() {
            Ok(docker) => {
                let egress_network = std::env::var(ENV_EGRESS_NETWORK)
                    .ok()
                    .map(|value| value.trim().to_owned())
                    .filter(|value| !value.is_empty());
                let egress_proxy_url = std::env::var(ENV_EGRESS_PROXY_URL)
                    .ok()
                    .map(|value| value.trim().trim_end_matches('/').to_owned())
                    .filter(|value| !value.is_empty())
                    .unwrap_or_else(|| DEFAULT_EGRESS_PROXY_URL.to_owned());
                let egress_policy_secret = std::env::var(ENV_EGRESS_POLICY_SECRET)
                    .ok()
                    .map(String::into_bytes)
                    .filter(|value| value.len() >= MIN_POLICY_SECRET_BYTES);
                let vpn_image = std::env::var(ENV_VPN_IMAGE)
                    .ok()
                    .map(|value| value.trim().to_owned())
                    .filter(|value| !value.is_empty());
                let credential_broker_url = std::env::var(ENV_CREDENTIAL_BROKER_URL)
                    .ok()
                    .map(|value| value.trim().to_owned())
                    .filter(|value| !value.is_empty())
                    .unwrap_or_else(|| DEFAULT_CREDENTIAL_BROKER_URL.to_owned());
                Self {
                    docker: Some(docker),
                    connect_error: None,
                    egress_network,
                    egress_proxy_url,
                    egress_policy_secret,
                    vpn_image,
                    credential_broker_url,
                }
            }
            Err(err) => {
                tracing::warn!(error = %err, "could not configure the Docker client");
                Self {
                    docker: None,
                    connect_error: Some(err.to_string()),
                    egress_network: None,
                    egress_proxy_url: DEFAULT_EGRESS_PROXY_URL.to_owned(),
                    egress_policy_secret: None,
                    vpn_image: None,
                    credential_broker_url: DEFAULT_CREDENTIAL_BROKER_URL.to_owned(),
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

    async fn start_vpn_sidecar(
        &self,
        spec: &Spec,
        egress_network: Option<&str>,
        policy_secret: Option<&[u8]>,
    ) -> Result<String, ComputerError> {
        let image = self.vpn_image.as_deref().ok_or_else(|| {
            ComputerError::Runtime(format!(
                "VPN environments require {ENV_VPN_IMAGE} to name a WireGuard proxy image"
            ))
        })?;
        let egress_network = egress_network.ok_or_else(|| {
            ComputerError::Runtime(
                "VPN sidecars require LANTING_COMPUTER_EGRESS_NETWORK".to_owned(),
            )
        })?;
        let policy_secret = policy_secret.ok_or_else(|| {
            ComputerError::Runtime(format!(
                "VPN sidecars require {ENV_EGRESS_POLICY_SECRET} with at least {MIN_POLICY_SECRET_BYTES} bytes"
            ))
        })?;
        let docker = self.docker()?;
        let name = vpn_container_name(&spec.id);
        let options = CreateContainerOptionsBuilder::new().name(&name).build();
        let body = vpn_container_body(
            spec,
            image,
            egress_network,
            policy_secret,
            &self.credential_broker_url,
        )?;
        docker
            .create_container(Some(options), body)
            .await
            .map_err(|err| ComputerError::Runtime(format!("create VPN sidecar failed: {err}")))?;
        if let Err(err) = docker
            .connect_network(
                egress_network,
                NetworkConnectRequest {
                    container: name.clone(),
                    endpoint_config: None,
                },
            )
            .await
        {
            remove_container_quietly(docker, &name, false).await;
            return Err(ComputerError::Runtime(format!(
                "connect VPN sidecar to egress network failed: {err}"
            )));
        }
        if let Err(err) = docker
            .start_container(&name, None::<StartContainerOptions>)
            .await
        {
            remove_container_quietly(docker, &name, false).await;
            return Err(ComputerError::Runtime(format!(
                "start VPN sidecar failed: {err}"
            )));
        }
        for _ in 0..50 {
            sleep(Duration::from_millis(100)).await;
            match docker
                .inspect_container(&name, None::<InspectContainerOptions>)
                .await
            {
                Ok(info) => match info.state.and_then(|state| state.status) {
                    Some(ContainerStateStatusEnum::RUNNING) => return Ok(name),
                    Some(ContainerStateStatusEnum::EXITED)
                    | Some(ContainerStateStatusEnum::DEAD) => {
                        remove_container_quietly(docker, &name, false).await;
                        return Err(ComputerError::Runtime(
                            "VPN sidecar exited before becoming ready".to_owned(),
                        ));
                    }
                    _ => {}
                },
                Err(err) => {
                    remove_container_quietly(docker, &name, false).await;
                    return Err(ComputerError::Runtime(format!(
                        "inspect VPN sidecar failed: {err}"
                    )));
                }
            }
        }
        remove_container_quietly(docker, &name, false).await;
        Err(ComputerError::Runtime(
            "VPN sidecar did not become ready".to_owned(),
        ))
    }
}

async fn remove_container_quietly(docker: &Docker, name: &str, keep_volume: bool) {
    let options = RemoveContainerOptionsBuilder::new()
        .force(true)
        .v(!keep_volume)
        .build();
    let _ = docker.remove_container(name, Some(options)).await;
}

#[derive(Serialize)]
struct EgressPolicyClaims<'a> {
    v: u8,
    tenant_id: String,
    computer_id: &'a str,
    allowed_hosts: &'a [String],
    network_secrets: &'a [String],
}

fn sign_egress_policy(
    tenant_id: lanting_types::TenantId,
    computer_id: &str,
    allowed_hosts: &[String],
    network_secrets: &[String],
    secret: &[u8],
) -> Result<String, ComputerError> {
    if secret.len() < MIN_POLICY_SECRET_BYTES {
        return Err(ComputerError::Runtime(format!(
            "{ENV_EGRESS_POLICY_SECRET} must contain at least {MIN_POLICY_SECRET_BYTES} bytes"
        )));
    }
    let payload = serde_json::to_vec(&EgressPolicyClaims {
        v: 1,
        tenant_id: tenant_id.to_string(),
        computer_id,
        allowed_hosts,
        network_secrets,
    })
    .map_err(|err| ComputerError::Runtime(format!("could not encode egress policy: {err}")))?;
    let mut mac = Hmac::<Sha256>::new_from_slice(secret)
        .map_err(|err| ComputerError::Runtime(format!("invalid egress policy secret: {err}")))?;
    mac.update(&payload);
    let signature = mac.finalize().into_bytes();
    Ok(format!(
        "{}.{}",
        URL_SAFE_NO_PAD.encode(payload),
        URL_SAFE_NO_PAD.encode(signature)
    ))
}

fn authenticated_proxy_url(
    spec: &Spec,
    proxy_url: &str,
    policy_secret: Option<&[u8]>,
) -> Result<String, ComputerError> {
    if spec.allowed_hosts.is_empty() && spec.network_secrets.is_empty() {
        return Ok(proxy_url.to_owned());
    }
    let secret = policy_secret.ok_or_else(|| {
        ComputerError::Runtime(format!(
            "restricted egress requires {ENV_EGRESS_POLICY_SECRET} with at least {MIN_POLICY_SECRET_BYTES} bytes"
        ))
    })?;
    let (scheme, authority) = proxy_url.split_once("://").ok_or_else(|| {
        ComputerError::Runtime("egress proxy URL must use the http://host:port form".to_owned())
    })?;
    if !scheme.eq_ignore_ascii_case("http")
        || authority.is_empty()
        || authority.contains('/')
        || authority.contains('@')
    {
        return Err(ComputerError::Runtime(
            "egress proxy URL must use http://host:port without credentials or a path".to_owned(),
        ));
    }
    let token = sign_egress_policy(
        spec.tenant_id,
        &spec.id,
        &spec.allowed_hosts,
        &spec.network_secrets,
        secret,
    )?;
    Ok(format!("{scheme}://{}:{token}@{authority}", spec.id))
}

fn vpn_container_name(computer_id: &str) -> String {
    format!("lanting-vpn-{computer_id}")
}

fn effective_proxy_url(spec: &Spec, default_proxy_url: &str) -> String {
    if spec.vpn_config.is_some() {
        format!("http://{}:3128", vpn_container_name(&spec.id))
    } else {
        default_proxy_url.to_owned()
    }
}

fn vpn_container_body(
    spec: &Spec,
    image: &str,
    egress_network: &str,
    policy_secret: &[u8],
    credential_broker_url: &str,
) -> Result<ContainerCreateBody, ComputerError> {
    let vpn_config = spec.vpn_config.as_deref().ok_or_else(|| {
        ComputerError::Runtime("VPN container requested without a WireGuard config".to_owned())
    })?;
    let secret = std::str::from_utf8(policy_secret).map_err(|_| {
        ComputerError::Runtime("egress policy secret must be valid UTF-8".to_owned())
    })?;
    if egress_network.trim().is_empty() {
        return Err(ComputerError::Runtime(
            "VPN sidecars require LANTING_COMPUTER_EGRESS_NETWORK".to_owned(),
        ));
    }
    let mut labels = HashMap::new();
    labels.insert("lanting.vpn.computer.id".to_owned(), spec.id.clone());
    labels.insert("lanting.vpn.computer.name".to_owned(), spec.name.clone());
    let host_config = HostConfig {
        // The sidecar starts on the default bridge so WireGuard can reach its
        // peer; the runtime then connects it to the internal computer network.
        network_mode: Some("bridge".to_owned()),
        cap_add: Some(vec!["NET_ADMIN".to_owned()]),
        cap_drop: Some(vec!["ALL".to_owned()]),
        devices: Some(vec![DeviceMapping {
            path_on_host: Some("/dev/net/tun".to_owned()),
            path_in_container: Some("/dev/net/tun".to_owned()),
            cgroup_permissions: Some("rwm".to_owned()),
        }]),
        sysctls: Some(HashMap::from([(
            "net.ipv4.conf.all.src_valid_mark".to_owned(),
            "1".to_owned(),
        )])),
        security_opt: Some(vec!["no-new-privileges".to_owned()]),
        ..Default::default()
    };
    Ok(ContainerCreateBody {
        image: Some(image.to_owned()),
        labels: Some(labels),
        env: Some(vec![
            format!(
                "LANTING_WIREGUARD_CONFIG_B64={}",
                STANDARD.encode(vpn_config.as_bytes())
            ),
            format!("LANTING_EGRESS_POLICY_SECRET={secret}"),
            format!("LANTING_CREDENTIAL_BROKER_URL={credential_broker_url}"),
            "LANTING_EGRESS_BIND=0.0.0.0".to_owned(),
            "LANTING_EGRESS_PORT=3128".to_owned(),
        ]),
        host_config: Some(host_config),
        ..Default::default()
    })
}

/// Builds the container body for `spec`.
///
/// Kept as a pure function so the security baseline can be reviewed (and
/// asserted in a unit test that needs no daemon).
pub(crate) fn container_body(
    spec: &Spec,
    egress_network: Option<&str>,
    egress_proxy_url: &str,
    policy_secret: Option<&[u8]>,
) -> Result<ContainerCreateBody, ComputerError> {
    if spec.vpn_config.is_some() && spec.allowed_hosts.is_empty() {
        return Err(ComputerError::Runtime(
            "VPN environments require at least one allowed host".to_owned(),
        ));
    }
    if (!spec.allowed_hosts.is_empty()
        || !spec.network_secrets.is_empty()
        || spec.vpn_config.is_some())
        && egress_network.is_none()
    {
        return Err(ComputerError::Runtime(
            "restricted egress requires LANTING_COMPUTER_EGRESS_NETWORK".to_owned(),
        ));
    }
    let proxy_url = authenticated_proxy_url(spec, egress_proxy_url, policy_secret)?;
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

    let mut env = spec
        .env_vars
        .iter()
        .map(|(key, value)| format!("{key}={value}"))
        .collect::<Vec<_>>();
    env.extend(
        spec.network_secrets
            .iter()
            .map(|name| format!("{name}=placeholder:{name}")),
    );
    env.extend([
        format!("HTTP_PROXY={proxy_url}"),
        format!("HTTPS_PROXY={proxy_url}"),
        "NO_PROXY=127.0.0.1,localhost".to_owned(),
        "LANTING_SECRET_PLACEHOLDER=placeholder:provider-key".to_owned(),
    ]);

    Ok(ContainerCreateBody {
        image: Some(spec.image.clone()),
        user: Some(CONTAINER_USER.to_owned()),
        working_dir: Some(WORKSPACE_DIR.to_owned()),
        labels: Some(labels),
        env: Some(env),
        host_config: Some(host_config),
        ..Default::default()
    })
}

#[async_trait]
impl ComputerRuntime for DockerRuntime {
    async fn start(&self, spec: &Spec) -> Result<Handle, ComputerError> {
        let docker = self.docker()?;
        let vpn_sidecar = if spec.vpn_config.is_some() {
            Some(
                self.start_vpn_sidecar(
                    spec,
                    self.egress_network.as_deref(),
                    self.egress_policy_secret.as_deref(),
                )
                .await?,
            )
        } else {
            None
        };
        let proxy_url = effective_proxy_url(spec, &self.egress_proxy_url);
        let body = match container_body(
            spec,
            self.egress_network.as_deref(),
            &proxy_url,
            self.egress_policy_secret.as_deref(),
        ) {
            Ok(body) => body,
            Err(err) => {
                if let Some(sidecar) = vpn_sidecar.as_deref() {
                    remove_container_quietly(docker, sidecar, false).await;
                }
                return Err(err);
            }
        };
        let options = CreateContainerOptionsBuilder::new().name(&spec.id).build();

        if let Err(err) = docker.create_container(Some(options), body).await {
            if let Some(sidecar) = vpn_sidecar.as_deref() {
                remove_container_quietly(docker, sidecar, false).await;
            }
            return Err(ComputerError::Runtime(format!(
                "create container failed: {err}"
            )));
        }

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
            if let Some(sidecar) = vpn_sidecar.as_deref() {
                remove_container_quietly(docker, sidecar, false).await;
            }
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
        remove_container_quietly(docker, &vpn_container_name(handle.as_str()), false).await;

        Ok(())
    }

    async fn status(&self, handle: &Handle) -> Result<ComputerState, ComputerError> {
        let docker = self.docker()?;
        let info = docker
            .inspect_container(handle.as_str(), None::<InspectContainerOptions>)
            .await
            .map_err(|err| ComputerError::Runtime(format!("inspect container failed: {err}")))?;

        let status = info.state.and_then(|state| state.status);
        let computer_state = match status {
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
        };
        if computer_state == ComputerState::Ready {
            let sidecar = vpn_container_name(handle.as_str());
            if let Ok(info) = docker
                .inspect_container(&sidecar, None::<InspectContainerOptions>)
                .await
                && !matches!(
                    info.state.and_then(|state| state.status),
                    Some(ContainerStateStatusEnum::RUNNING)
                )
            {
                return Ok(ComputerState::Suspended);
            }
        }
        Ok(computer_state)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec() -> Spec {
        Spec {
            tenant_id: lanting_types::TenantId::new(uuid::Uuid::from_u128(1)),
            id: "computer-1".to_owned(),
            name: "demo".to_owned(),
            image: "lanting-computer:dev".to_owned(),
            cpu_limit: 2,
            memory_mb: 1024,
            volume_key: "vol-1".to_owned(),
            env_vars: BTreeMap::from([("RUST_LOG".to_owned(), "debug".to_owned())]),
            allowed_hosts: Vec::new(),
            network_secrets: Vec::new(),
            vpn_config: None,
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
        let spec = spec();
        let debug = format!("{spec:?}");
        assert!(debug.contains("RUST_LOG"));
        assert!(!debug.contains("\"debug\""));
        let body =
            container_body(&spec, None, DEFAULT_EGRESS_PROXY_URL, None).expect("container body");
        let env = body.env.clone();
        let host = body.host_config.expect("host config must be set");

        assert_eq!(body.image.as_deref(), Some("lanting-computer:dev"));
        assert_eq!(body.user.as_deref(), Some("1000:1000"));
        assert_eq!(body.working_dir.as_deref(), Some("/workspace"));
        assert_eq!(host.readonly_rootfs, Some(true));
        assert_eq!(host.network_mode.as_deref(), Some("none"));
        assert_eq!(host.memory, Some(1024 * 1024 * 1024));
        assert_eq!(host.nano_cpus, Some(2_000_000_000));
        assert!(
            env.as_ref()
                .is_some_and(|env| env.iter().any(|item| item.starts_with("HTTP_PROXY=")))
        );
        assert!(
            env.as_ref()
                .is_some_and(|env| env.iter().any(|item| item == "RUST_LOG=debug")),
            "non-secret environment variables must reach the container"
        );
        let proxied = container_body(
            &spec,
            Some("lanting-internal"),
            DEFAULT_EGRESS_PROXY_URL,
            None,
        )
        .expect("proxied container body");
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

    #[test]
    fn restricted_egress_embeds_a_signed_policy_in_the_proxy_url() {
        let mut spec = spec();
        spec.allowed_hosts = vec![".github.com".to_owned(), "api.openai.com".to_owned()];
        spec.network_secrets = vec!["API_KEY".to_owned()];
        let secret = b"0123456789abcdef0123456789abcdef";
        let body = container_body(
            &spec,
            Some("lanting-internal"),
            DEFAULT_EGRESS_PROXY_URL,
            Some(secret),
        )
        .expect("signed policy");
        let env = body.env.expect("container env");
        let proxy = env
            .iter()
            .find_map(|item| item.strip_prefix("HTTP_PROXY=").map(str::to_owned))
            .expect("HTTP_PROXY");
        let credentials = proxy
            .strip_prefix("http://")
            .and_then(|value| value.strip_suffix("@lanting-egress:3128"))
            .expect("authenticated proxy URL");
        let (computer_id, token) = credentials.split_once(':').expect("proxy credentials");
        assert_eq!(computer_id, "computer-1");
        let (payload, signature) = token.split_once('.').expect("signed token");
        let payload = URL_SAFE_NO_PAD.decode(payload).expect("policy payload");
        let signature = URL_SAFE_NO_PAD.decode(signature).expect("policy signature");
        let mut mac = Hmac::<Sha256>::new_from_slice(secret).unwrap();
        mac.update(&payload);
        assert_eq!(mac.finalize().into_bytes().as_slice(), signature);
        let claims: serde_json::Value = serde_json::from_slice(&payload).unwrap();
        assert_eq!(claims["computer_id"], serde_json::json!("computer-1"));
        assert_eq!(
            claims["allowed_hosts"],
            serde_json::json!([".github.com", "api.openai.com"])
        );
        assert_eq!(claims["network_secrets"], serde_json::json!(["API_KEY"]));
        assert_eq!(claims["tenant_id"], spec.tenant_id.to_string());
        assert!(
            env.iter().any(|item| item == "API_KEY=placeholder:API_KEY"),
            "network secrets must be exposed only as placeholders"
        );

        assert!(
            container_body(&spec, None, DEFAULT_EGRESS_PROXY_URL, Some(secret)).is_err(),
            "restricted egress needs the internal egress network"
        );
        assert!(
            container_body(
                &spec,
                Some("lanting-internal"),
                DEFAULT_EGRESS_PROXY_URL,
                None,
            )
            .is_err(),
            "restricted egress needs a signing secret"
        );
    }

    #[test]
    fn vpn_sidecar_gets_isolated_network_and_never_exposes_plaintext_config() {
        let mut spec = spec();
        spec.allowed_hosts = vec!["api.example.invalid".to_owned()];
        spec.vpn_config = Some("[Interface]\nPrivateKey = test-only\n".to_owned());
        let secret = b"0123456789abcdef0123456789abcdef";
        assert_eq!(
            effective_proxy_url(&spec, DEFAULT_EGRESS_PROXY_URL),
            "http://lanting-vpn-computer-1:3128"
        );
        let debug = format!("{spec:?}");
        assert!(!debug.contains("PrivateKey"));
        assert!(debug.contains("vpn_configured: true"));

        let body = vpn_container_body(
            &spec,
            "lanting-vpn:local",
            "lanting-internal",
            secret,
            DEFAULT_CREDENTIAL_BROKER_URL,
        )
        .expect("VPN sidecar body");
        let host = body.host_config.expect("host config");
        assert_eq!(body.image.as_deref(), Some("lanting-vpn:local"));
        assert_eq!(host.network_mode.as_deref(), Some("bridge"));
        assert_eq!(host.cap_add, Some(vec!["NET_ADMIN".to_owned()]));
        assert_eq!(host.cap_drop, Some(vec!["ALL".to_owned()]));
        assert_eq!(
            host.devices
                .as_ref()
                .and_then(|devices| devices.first())
                .and_then(|device| device.path_on_host.as_deref()),
            Some("/dev/net/tun")
        );
        let env = body.env.expect("sidecar env");
        assert!(
            env.iter()
                .any(|item| item.starts_with("LANTING_WIREGUARD_CONFIG_B64="))
        );
        assert!(!env.iter().any(|item| item.contains("PrivateKey")));
    }
}
