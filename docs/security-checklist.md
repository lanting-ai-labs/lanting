# Security Checklist

Use this list before exposing a lanting deployment to untrusted users.

## Client capabilities

- `apps/client/nsh.json` keeps `network.hosts` to `api.lanting.example`.
- `openUrl.schemes` is limited to `https` and `lanting`.
- `webview.hosts` is limited to `api.lanting.example`.
- Do not add `"*"`, shell execution, filesystem roots or clipboard capabilities
  without a separate threat review.

## Identity and secrets

- Configure OIDC issuer/audience; never expose the dev bearer token in
  production.
- SAML SSO requires signed assertions, bounded metadata, short-lived one-time
  RelayState/code records, assertion-ID replay protection and a 32-byte session
  signing secret.
- Workspace auto-join only accepts a DNS-verified domain and an identity provider
  assertion that marks the email as verified (`email_verified` for OIDC or a
  signed SAML email attribute). Automatic roles are limited to `member` and
  `viewer`, existing memberships are never overwritten, and explicit space
  selection cannot cross into a workspace that did not verify that domain.
- Workspace IP allowlists are enforced after authentication and before every
  REST, SSE and WebSocket handler. Only proxies in
  `LANTING_TRUSTED_PROXY_CIDRS` may supply `X-Forwarded-For`; the resolver
  strips trusted hops right-to-left and fails closed when non-empty policies
  lack valid client-address evidence.
- Audit streaming signing secrets are generated with 256 bits of randomness,
  stored only as `LANTING_MASTER_KEY` AEAD ciphertext, and returned once on
  creation or rotation. Deliveries use a transactional outbox, HMAC-SHA256 over
  timestamp and body, bounded retries, no redirect following, and HTTPS outside
  loopback.
- Desktop access tokens live in Keychain/Credential Manager/Secret Service.
  Mobile/web Storage is only the documented fallback where no native vault API
  exists.
- Model service keys, model configuration tokens and MCP bearer tokens are AEAD ciphertext in Postgres. The master key
  comes from the environment/secret manager and never enters the database.
- Personal environment secrets use the same AEAD master key, are listed without
  ciphertext or plaintext, and resolve only for their owning user. Shared
  environment profiles store required secret names only; creating a computer
  injects only the caller's own values into that caller's container.
- PAT plaintext is returned once and only its SHA-256 hash is stored.
- Canvas download tickets are random bearer tokens stored only as SHA-256 hashes,
  expire after 30–600 seconds, and are purged by the worker.
- Video understanding accepts at most 25 MiB / 10 minutes per attachment, runs
  `ffprobe`/`ffmpeg` with per-command timeouts and bounded output, and is only
  exposed by the server process; run untrusted media workloads behind the same
  egress and container isolation as the rest of the gateway.
- Release private keys stay outside the repository; CI writes them only to
  `$RUNNER_TEMP` with mode `0600`.

## Tenant isolation and authorization

- Application pods connect as `lanting_app` (non-owner, `NOBYPASSRLS`).
- Every tenant query goes through `Store::begin_tenant`; RLS is enabled and
  forced on all tenant-scoped tables.
- Mutations check `lanting-authz`; credential/tooling management is admin/owner
  only.
- CI runs the two-tenant RLS suite and migration invariant tests.

## Tools and remote computers

- MCP tools are namespaced and filtered by per-server allowlists and approval
  policy; `auto` should be reserved for trusted internal servers.
- `computer_exec` and `computer_fs` default to human approval.
- Run-level permission modes default to `request`. `approve_for_me` converts
  `ask` policies to auto approval; `full_access` also bypasses policy-level
  `deny`, but never overrides an Agent tool allowlist or a hard PreToolUse hook
  block.
- `full_access` does not create a computer by itself. Host execution is enabled
  only when the worker has `LANTING_LOCAL_COMPUTER_ENABLED=true` and a reachable
  local `computerd`; otherwise tools fail with `no computer is attached to this
  run`. Treat local computer mode as host-level code execution and enable it
  only for trusted self-hosted installations.
- Always set `LANTING_COMPUTERD_TOKEN` when `computerd` binds a non-loopback
  address. The token is required by `exec`, `fs`, `browser` and `terminal`;
  `/healthz` stays public for probes. Restrict port 7777 with a firewall to the
  container bridge and localhost, rotate the token if it leaks, and prefer a
  narrow `LANTING_COMPUTERD_WORKSPACE` over `$HOME` or `/`.
- Computer containers use non-root, read-only rootfs, dropped capabilities,
  `no-new-privileges`, cgroup limits and no direct network. Containers are not a
  security boundary for untrusted model code; production must use the
  Firecracker runtime or an equivalent microVM.
- Per-environment egress allowlists are HMAC-signed by the runtime, bound to the
  computer ID, verified by the proxy, and cannot be widened by the container.
  The proxy rejects non-public DNS results by default to prevent metadata and
  loopback access.
- `network_secrets` are never injected as plaintext. The container receives
  `placeholder:<name>` values only; the proxy exchanges a valid signed policy
  token plus the proxy-only bearer secret at `/internal/egress/credentials`,
  receives `Cache-Control: no-store` values for the computer owner, and
  substitutes plain HTTP headers only. The container never receives the shared
  signing/broker secret.
- WireGuard configurations live in the personal secret vault and are passed
  only to a per-computer VPN sidecar with `NET_ADMIN` and `/dev/net/tun`.
  Workload containers reach only the sidecar's policy proxy, not its bridge
  interface or WireGuard configuration.
- Provider secrets never enter computer images; inject placeholders and proxy
  credentials from the host.

## Egress and data

- Keep Selkies, computerd, PostgreSQL, Redis and S3 on private networks.
- Restrict worker egress to approved model/MCP endpoints; block link-local and
  metadata addresses.
- Builder and workspace domain verification only query the configured
  DNS-over-HTTPS endpoint for public hostnames; they never fetch the
  user-supplied website.
- MCP App HTML is untrusted: render it only inside the nested sandboxed WebView
  without same-origin access, popups or network navigation, with a restrictive
  CSP and no application credentials injected into the frame.
- MCP App `tools/call` requests are re-authorized by the gateway against the
  caller's role, Server allowlist, approval policy and per-user OAuth grant;
  `ask` policy requires an explicit host confirmation and `approved` flag;
  Widget HTML never receives MCP tokens.
- S3 presigned URLs are short-lived and scoped to one object.
- Delete or redact user content according to retention policy; audit events
  contain action metadata, not credentials.

## Release and operations

- Sign app packages and extension packages with `nsh publish`; verify update
  manifests with `nsh verify` before publishing.
- Keep `SHA256SUMS` and its detached signature with every non-NSH artifact.
- Monitor run quota, token usage, audit records and failed authentication.
- Run `cargo fmt --all --check`, Clippy with `-D warnings`, workspace tests, NSH
  check/tests and `cargo deny check licenses` before release.
