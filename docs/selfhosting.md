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

### Local desktop executor

Local tools no longer call a container-visible `computerd`. Pair the desktop
with `POST /local-executor/devices`, then run `lanting-local-executor` with
the one-time device token, the control-plane URL, and a local grant map:

```bash
LANTING_CONTROL_PLANE_URL=https://lanting.example \
LANTING_DEVICE_TOKEN='ld.<tenant>.<secret>' \
LANTING_WORKSPACE_GRANTS='{"<grant-uuid>":"/home/ada/project"}' \
lanting-local-executor
```

The executor opens no listening port. It registers only a path digest, pulls
leased jobs over an authenticated outbound connection, and returns results.
The worker uses the matching internal proxy:

```text
LANTING_GATEWAY_URL=https://lanting.example
LANTING_LOCAL_EXECUTOR_TOKEN=<shared worker-to-gateway token>
LANTING_COMPUTERD_TOKEN=<the same shared token>
```

`request` and `approve_for_me` are rejected unless the executor can start its
OS sandbox; `full_access` is the only mode sent to the host process. There is
no fallback to `host.containers.internal`, a cloud computer, or the worker.
Cloud computers remain available as an explicitly selected target.

Build the desktop executor with `scripts/build-local-executor.sh`. On Windows
that script also places `lanting-sandbox-win.exe` beside the executor. The
helper starts commands in an AppContainer with no capabilities and assigns
them to a kill-on-close Job Object; only the granted workspace receives an ACL
for the AppContainer SID. Browser actions use the same boundary through
Bubblewrap on Linux, Seatbelt on macOS, or the AppContainer helper on Windows.

### Feishu bots

When `LANTING_MASTER_KEY` is configured, the worker keeps one outbound Feishu
long connection for every enabled bot. No public callback URL is required.
Private chats and group messages that explicitly mention the bot are mapped to
persistent Lanting sessions; connector task output is replied in the original
thread. A Feishu `open_id` must be linked to a current space member through
`POST /feishu-bots/{id}/bind` before it can start a run. Feishu-triggered runs
only use `request` or `approve_for_me`; `full_access` is rejected.
For browser-based linking, set `LANTING_FEISHU_OAUTH_REDIRECT_URI` to the
public `https://…/feishu-oauth/callback` URL registered in the Feishu app and
use “通过飞书授权绑定” in the connector panel. The one-time state expires after
ten minutes.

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

## 4. Model configuration

All model settings live in **Settings → Model configuration** for each
workspace. Administrators add provider credentials with an explicit base URL,
or team model configurations with a base URL, token and model catalogue. The
same page selects the workspace defaults for chat, embeddings, speech
synthesis and transcription. Personal model configurations are limited to
their owner's chat requests.

Model keys, endpoints, defaults and extra model metadata are no longer read
from deployment environment variables. Existing deployments must enter those
values in the settings UI; environment values are intentionally not imported.
`LANTING_MASTER_KEY` remains required so stored tokens stay encrypted.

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
