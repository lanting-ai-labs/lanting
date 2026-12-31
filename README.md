English | [简体中文](README.zh-CN.md)

<p align="center">
  <img src="docs/assets/hero.png" alt="Lanting AI workspace showing an agent knowledge search and an owner-ready launch readiness brief" width="100%">
</p>

# Lanting

**Open-source, self-hosted AI workspace for teams.**

Lanting brings multi-model chat, agents, MCP, knowledge, memory, remote computers,
and audit governance into one deployable workspace. The Rust server and one NSH
TSX client cover desktop, web, and mobile.

[Website](https://lanting-ai-labs.github.io/lanting/) · [Quick Start](#local-development) · [Self-hosting](docs/selfhosting.md) · [Documentation](#documentation) · [Releases](https://github.com/lanting-ai-labs/lanting/releases)

[![Latest release](https://img.shields.io/github/v/release/lanting-ai-labs/lanting?display_name=tag&sort=semver)](https://github.com/lanting-ai-labs/lanting/releases/latest)
[![CI](https://github.com/lanting-ai-labs/lanting/actions/workflows/ci.yml/badge.svg)](https://github.com/lanting-ai-labs/lanting/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-green.svg)](LICENSE)

The name comes from Wang Xizhi's *Lantingji Xu*. Its image of people gathering
from near and far reflects collaboration between members and agents in a shared
workspace; its attention to the wider world reflects discovering knowledge,
using tools, and preserving traceable results in one place. See
[`docs/brand.md`](docs/brand.md) for the naming and product principles.

## Capabilities

- **Conversation and collaboration**: streaming responses, stop and queue,
  multi-model selection, branches, message feedback, persistent drafts, session
  export, and inline `@agent` selection. Model and reasoning effort are configured
  together, while paired tool calls and results are grouped behind a compact
  execution entry showing status and progress. Shell steps expose the command,
  separate output and success/failure state; reasoning, MCP Apps, sources and
  approvals remain available in place.
- **Command line client**: `lanting-cli` shares the desktop client's server config
  and OS credential store, supports streaming chat, sessions, spaces, models,
  projects, agents, knowledge, files, tasks, artifacts, MCP/Skills, plugins,
  connectors, team policy, computers and browser control, audit, and a generic
  `api` escape hatch for every route.
- **Agents and tools**: custom agents, version history, Agent Store, MCP, Skills,
  HTTP Actions, lifecycle Hooks, sub-agent teams, budgets, and cascading
  cancellation. Custom Webhook connectors let external data sources trigger a
  bound Agent with a JSON payload. Runs support request approval, automatic
  approval, and full access.
- **Model configuration**: team and personal providers configured with a base URL
  and token. Users can fetch available models, choose the models to enable, and
  edit context size, output limit, multimodal input, tool use, and reasoning
  capabilities. Platform credentials choose from the server's supported provider
  catalogue, and every model picker reads from the configured model list.
- **Projects and code authorization**: projects can reference GitHub/GitLab
  repositories, while desktop clients can bind a device-local folder that becomes
  the default workspace for interactive local-computer runs. Personal
  authorization manages GitHub and GitLab together through a service URL and token.
- **Plugin extensions**: team-distributed plugins, custom JSON manifests and
  composer commands, signed `.nshpkg` extensions, and configurable plugin markets.
- **Knowledge and memory**: object storage uploads, document parsing,
  structure-aware chunking, pgvector and full-text hybrid retrieval, citations,
  and traceable user, space, and project memories.
- **Remote computers**: Docker and Firecracker runtimes, terminal and file tools,
  direct browser control, outbound proxies, environment templates, personal
  secrets, and VPN boundaries. Self-hosted deployments can connect a local
  `computerd`.
- **Files and content creation**: personal file libraries, document and media
  understanding, image and video generation, artifacts, presentations,
  collaboration, and public Sites.
- **Team governance**: OIDC, SAML, SCIM, PATs, service accounts, RBAC, PostgreSQL
  RLS, Legal Hold, compliance export, retention policies, quotas, audit events,
  and webhooks.
- **Multi-platform delivery**: desktop, web, and mobile share one client codebase.
  Desktop windows open centered, keep a usable default size, and exit when the
  last window closes. Signed packages, OTA updates, and platform installers are
  produced by the release workflow.

The complete capability reference is in [`docs/capabilities.md`](docs/capabilities.md).

## Architecture

```mermaid
flowchart LR
    subgraph clients["NSH client"]
        desktop["Desktop"]
        web["Web"]
        mobile["Mobile"]
    end

    gateway["gateway<br/>HTTP / SSE / WebSocket"]

    subgraph data["Data"]
        postgres[("PostgreSQL + pgvector")]
        redis[("Redis")]
        s3[("S3 / MinIO")]
    end

    worker["worker<br/>Agent runtime"]
    computer["remote computer<br/>computerd"]

    desktop --> gateway
    web --> gateway
    mobile --> gateway
    gateway --> postgres
    gateway --> redis
    gateway --> s3
    gateway --> worker
    worker --> postgres
    worker --> redis
    worker --> s3
    worker --> computer
```

The server is the source of truth. REST provides the management plane, SSE carries
run events and resumable streams, and WebSocket supports terminals, desktop
streaming, and artifact collaboration. PostgreSQL Row Level Security enforces
tenant isolation below the application role. See
[`docs/architecture.md`](docs/architecture.md) and [`docs/adr/`](docs/adr/).

## Repository Layout

```text
.
├── crates/
│   ├── types/       # shared domain types and event protocol
│   ├── config/      # environment configuration
│   ├── store/       # PostgreSQL migrations, RLS, repositories
│   ├── auth/        # OIDC, SAML, PAT, and service account authentication
│   ├── authz/       # roles and action authorization
│   ├── provider/    # OpenAI, Anthropic, Gemini, OpenAI-compatible providers
│   ├── agent/       # run execution, context planning, tools, approvals
│   ├── knowledge/   # ingestion, chunking, embeddings, hybrid retrieval
│   ├── tools/       # built-in tools, command rules, integrations
│   ├── skills/      # SKILL.md parsing and progressive disclosure
│   ├── mcp/         # MCP clients, resources, and prompt bridge
│   ├── computer/    # remote computer lifecycle and runtimes
│   ├── computerd/   # PTY, filesystem, exec, and browser daemon
│   ├── gateway/     # NSH gateway and API
│   ├── server/      # API service entry points
│   └── worker/      # runs, ingestion, summaries, audit delivery, cleanup
├── apps/client/     # shared NSH client
├── images/          # remote computer, egress proxy, VPN, streaming images
├── scripts/         # build, release, and deployment scripts
├── packages/schema/ # TypeScript contracts generated from Rust types
├── deploy/          # Docker Compose and Helm
└── docs/            # architecture, capabilities, brand, deployment, security
```

## Local Development

### 1. Start dependencies

```bash
docker compose -f deploy/docker-compose.yml up -d
```

The containers initialize PostgreSQL roles in order, apply
`crates/store/migrations/*.sql`, and grant the application role access.

### 2. Configure the environment

```bash
export LANTING_DATABASE_URL='postgres://lanting_app:lanting_app_dev_changeme@localhost:5432/lanting'
export LANTING_REDIS_URL='redis://localhost:6379'
export LANTING_DEV_TOKEN='dev-token'
export LANTING_MASTER_KEY="$(openssl rand -hex 32)"
```

`LANTING_DATABASE_URL` must use an application role constrained by RLS.
`LANTING_MASTER_KEY` is supplied only through the environment and must never be
committed. Without it, model credentials and model configuration tokens cannot be
saved, although local mock-model runs still work.

### 3. Start the server

```bash
cargo run -p lanting-server
cargo run -p lanting-worker
cargo run -p lanting-computerd
```

### 4. Start the client

```bash
mise x nsh@0.11.1 -- nsh run apps/client --target linux
```

Other targets are `web`, `macos`, `windows`, `ios`, and `android`. See
[`apps/client/README.md`](apps/client/README.md) for details.

## Build and Release

Build and test the Rust workspace:

```bash
cargo build --workspace --release
cargo test --workspace
cargo clippy --all-targets -- -D warnings
```

Build client packages locally:

```bash
LANTING_ALLOW_UNSIGNED=1 scripts/build-client-release.sh linux web
```

Artifacts are written to `dist/client`. On Linux, the local installer is:

```bash
scripts/install-client-linux.sh
```

Pushing a tag matching `vMAJOR.MINOR.PATCH[-prerelease]` starts the unified
release workflow. It builds the server bundle, GHCR image, standalone
`lanting-cli` archives for Linux, macOS and Windows, desktop, web, and mobile
clients, generates OTA metadata and checksums, and publishes a GitHub Release.
Stable versions update the container `latest` tag; prerelease tags and
incomplete product bundles do not. See
[`docs/deployment.md`](docs/deployment.md) for signing secrets and manual reruns.

## Self-Hosting

The single-node team edition uses the repository root `Dockerfile` and
`deploy/compose.yaml`:

```bash
scripts/selfhost-env.sh deploy/selfhost.env
# Edit deploy/selfhost.env with the admin email/password and optional OIDC settings.
docker compose --env-file deploy/selfhost.env -f deploy/compose.yaml up -d
docker compose --env-file deploy/selfhost.env -f deploy/compose.yaml \
  --profile bootstrap run --rm bootstrap
```

The image contains `lanting-server`, `lanting-worker`, `lanting-migrate`,
`lanting-bootstrap`, and the NSH web client. OIDC, SAML, backup and restore, and
upgrade instructions are in [`docs/selfhosting.md`](docs/selfhosting.md).

The first self-hosted login uses `LANTING_ADMIN_EMAIL` and
`LANTING_ADMIN_PASSWORD`. The client requires a password change and workspace
initialization before normal use. The desktop client stores its server address
in its own `~/.config/lanting/client.json` directory, or the corresponding
macOS/Windows application configuration directory, and can change it without a
rebuild.

The login page supports platform accounts and OIDC, SAML, or custom OAuth. The
password login remains available when an identity provider is configured.
Self-hosted administrators can maintain these settings under Settings > Server.

To let full-access runs operate directly on the host, build and install local
`computerd` before starting the Podman or Docker stack:

```bash
cargo build --release -p lanting-computerd
scripts/install-local-computerd.sh
```

The installer creates a bearer token, writes
`~/.config/lanting/selfhost.env`, and starts the `lanting-computerd` user
service. The daemon listens on `0.0.0.0:7777` with `$HOME` as its workspace
because rootless Podman reaches the host through `host.containers.internal`.
Restrict port 7777 to the container bridge or local host with a firewall.
`LANTING_COMPUTERD_WORKSPACE` can reduce the accessible directory.

## Security and Compliance

- Tenant tables use enforced PostgreSQL RLS; the application role is not a table
  owner and cannot bypass RLS.
- Model credentials, model configuration tokens, PATs, OAuth tokens, webhook
  secrets, and environment secrets are encrypted at rest. APIs return only
  redacted metadata.
- Generated commands and write operations follow tool policy and approval mode.
  Remote computers have no public network by default and use an egress proxy
  allowlist.
- Legal Hold, compliance search and export, audit delivery, workspace IP
  allowlists, verified domains, and locked conversations are supported.

Review [`docs/security-checklist.md`](docs/security-checklist.md) before production
deployment.

## Documentation

- [`docs/brand.md`](docs/brand.md): name, meaning, visual system, product principles
- [`docs/capabilities.md`](docs/capabilities.md): complete capability reference
- [`docs/cli.md`](docs/cli.md): CLI installation, commands, streaming chat and scripting
- [`docs/architecture.md`](docs/architecture.md): architecture, data model, APIs
- [`docs/selfhosting.md`](docs/selfhosting.md): single-node and team self-hosting
- [`docs/deployment.md`](docs/deployment.md): production deployment and releases
- [`docs/security-checklist.md`](docs/security-checklist.md): security baseline
- [`docs/dependency-policy.md`](docs/dependency-policy.md): dependency and license policy
- [`docs/adr/`](docs/adr/): architecture decision records

## License

MIT. See [LICENSE](LICENSE).
