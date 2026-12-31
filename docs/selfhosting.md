# Self-hosting lanting

The supported single-node path is Docker Compose. It runs PostgreSQL with
pgvector, Redis, MinIO, migrations, the Rust server and the Rust worker. The
server image also contains the NSH Web client and serves it on the same origin
as the API.

## 1. Prepare secrets

```bash
scripts/selfhost-env.sh deploy/selfhost.env
```

The script creates random database, S3, master-key and development-token
values with mode `0600`. Never commit `deploy/selfhost.env`.

For a self-hosted password login, also set the preconfigured administrator
account. `scripts/selfhost-env.sh` generates a random initial password:

```dotenv
LANTING_ADMIN_EMAIL=admin@example.com
LANTING_ADMIN_PASSWORD=<initial-password>
LANTING_ADMIN_DISPLAY_NAME=Administrator
LANTING_WORKSPACE_NAME=Lanting
```

The administrator is created on first server startup with
`must_change_password=true` and `setup_completed=false`. The first successful
login in the client must change the password and complete the workspace
initialization wizard before normal use. Restarting the server never resets a
password that has already been changed. Leave `LANTING_ADMIN_EMAIL` empty to
keep the legacy development bearer-token mode.

For a team deployment, configure an OIDC provider before starting:

```dotenv
LANTING_OIDC_ISSUER=https://id.example.com
LANTING_OIDC_AUDIENCE=lanting
LANTING_OIDC_CLIENT_ID=lanting-client
LANTING_DEFAULT_TENANT_ID=00000000-0000-0000-0000-000000000000
```

The default tenant fallback is intended for single-tenant installations. For
multiple tenants, configure the IdP to add a trusted `tenant_id` UUID claim to
access tokens. Access tokens must include `sub` and `email`; `space_id` and
`role` are deliberately ignored and resolved from the database membership on
every request.

For a local Zitadel development instance and its client/claim setup, see
[`deploy/zitadel/README.md`](../deploy/zitadel/README.md).

Configure these redirect URIs on the OIDC client:

- Web: `https://lanting.example.com/auth/callback`
- Desktop loopback: `http://127.0.0.1/callback`
- Mobile/custom scheme: `lanting://auth/callback`

For SAML 2.0 SSO, configure the SP metadata URL
`https://lanting.example.com/auth/saml/metadata` at the IdP and set:

```dotenv
LANTING_SAML_IDP_METADATA_FILE=/run/secrets/idp-metadata.xml
LANTING_SAML_ENTITY_ID=https://lanting.example.com/auth/saml/metadata
LANTING_SAML_ACS_URL=https://lanting.example.com/auth/saml/acs
LANTING_SAML_DEFAULT_TENANT_ID=00000000-0000-0000-0000-000000000000
LANTING_SAML_SESSION_SECRET=<at-least-32-random-bytes>
LANTING_SAML_EMAIL_ATTRIBUTE=email
LANTING_SAML_DISPLAY_NAME_ATTRIBUTE=displayName
```

`LANTING_SAML_IDP_METADATA` may provide the XML inline instead of a file. The
IdP must sign assertions with an RSA/ECDSA key of at least 2048 bits and
include the configured email attribute (or an email-shaped NameID). Assertion
IDs are retained until their replay window ends; RelayState and exchanged
codes are one-time and short-lived.

Video understanding uses `ffprobe` and `ffmpeg` on the server to extract bounded
frames and an audio track from uploaded videos (up to 25 MB and 10 minutes).
The official container image installs both tools. For a binary deployment,
install `ffmpeg` and `ffprobe` on the host or set `LANTING_FFMPEG_BIN` and
`LANTING_FFPROBE_BIN` to their absolute paths. Audio transcription is optional:
when no OpenAI transcription credential is configured, frames and video
metadata still reach the model.

## 2. Start the stack

```bash
docker compose --env-file deploy/selfhost.env -f deploy/compose.yaml up -d
```

The migration service must complete before server and worker start. The server
exposes `/healthz` and `/readyz`; the latter verifies PostgreSQL.

### Local computer daemon (host execution)

`full_access` only bypasses tool approval; the run still needs an attached
computer. A self-hosted stack can attach the host itself through a local
`computerd`:

```bash
cargo build --release -p lanting-computerd
scripts/install-local-computerd.sh
```

The script writes `LANTING_COMPUTERD_ADDR=0.0.0.0:7777`,
`LANTING_COMPUTERD_WORKSPACE=$HOME`, a random `LANTING_COMPUTERD_TOKEN`, and
the container-facing URLs (`http://host.containers.internal:7777` and
`ws://host.containers.internal:7777/terminal`) into
`~/.config/lanting/selfhost.env`, then enables the
`lanting-computerd.service` user unit. The server and worker must receive the
same token and URLs; the bundled `deploy/compose.yaml` already forwards these
variables. Set `LANTING_LOCAL_COMPUTER_ENABLED=true` on the worker to fall back
to the built-in local computer id when a space has no ready cloud computer.

Rootless Podman reaches the host through `host.containers.internal`, which is
why the daemon binds a non-loopback address. Restrict TCP port 7777 with the
host firewall to the container bridge and localhost, or change
`LANTING_COMPUTERD_ADDR` to a private bridge address. The bearer token is
required for every endpoint except `/healthz`; keep it out of logs and version
control. Narrow `LANTING_COMPUTERD_WORKSPACE` if the model should not see the
entire home directory.

Desktop clients can bind a project to a local folder. The absolute path stays
in the client's own config directory and is sent as `workspace_root` only for
interactive runs. The worker validates it through `computerd` and rejects
paths outside `LANTING_COMPUTERD_WORKSPACE`; repository URLs stored on the
project are shared metadata and are not automatically cloned.

If you do not want host execution, leave `LANTING_LOCAL_COMPUTER_ENABLED=false`
and do not install the daemon; cloud computers created through the API continue
to work as before.

## 3. Bootstrap the first owner

Set the tenant id and owner email in the env file, then run the one-off
bootstrap service:

```bash
docker compose --env-file deploy/selfhost.env -f deploy/compose.yaml \
  --profile bootstrap run --rm bootstrap
```

The command creates the tenant, the `General` space and a seven-day, single-use
owner invitation. Copy the printed `owner_invite_token` into the client under
**Settings → Team → Accept invitation** after signing in with OIDC. Further
members are invited from the same panel with a space and role.

## 4. Provider credentials

Each space can store model service keys and team/personal model configurations
through the settings UI. Model configurations accept a base URL and token,
fetch models from an OpenAI-compatible `/models` endpoint, and let users adjust
context window, maximum output, multimodal, tool and reasoning capabilities.
Deployment-level fallbacks use `LANTING_OPENAI_API_KEY`,
`LANTING_ANTHROPIC_API_KEY`, `LANTING_GEMINI_API_KEY` and
`LANTING_OPENAI_COMPAT_API_KEY`; keep them in `deploy/selfhost.env` or an
external secret manager.

For an OpenAI-compatible gateway, set `LANTING_DEFAULT_PROVIDER=openai-compat`,
`LANTING_OPENAI_COMPAT_BASE_URL` and `LANTING_DEFAULT_MODEL`. Gateways whose
model ids are not in the built-in catalogue can advertise them with
`LANTING_EXTRA_MODELS`, a JSON array such as
`[{"provider":"openai-compat","id":"custom-model","display_name":"Custom"}]`.
Optional per-model `capabilities` fields override the conservative defaults.

The Compose profile defaults `LANTING_EXPERIMENTAL_FEATURES=false`, keeping
the core team workspace focused on chat, knowledge and approved tools. Set it
to `true` to expose the existing cloud-computer and agent-team panels.

## Backup and restore

```bash
scripts/backup-selfhost.sh backups/2026-12-26
scripts/restore-selfhost.sh backups/2026-12-26
```

The backup contains a PostgreSQL custom-format dump and the MinIO data volume.
Stop server and worker before a restore, then restart them after the restore.

## Upgrades

1. Back up first.
2. Set `LANTING_IMAGE` to the new pinned GHCR tag.
3. Run `docker compose ... pull`.
4. Run `docker compose ... up -d`; the migration service applies additive
   migrations before the application starts.
