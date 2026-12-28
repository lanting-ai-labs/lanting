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
- Desktop access tokens live in Keychain/Credential Manager/Secret Service.
  Mobile/web Storage is only the documented fallback where no native vault API
  exists.
- BYOK keys and MCP bearer tokens are AEAD ciphertext in Postgres. The master key
  comes from the environment/secret manager and never enters the database.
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
- Computer containers use non-root, read-only rootfs, dropped capabilities,
  `no-new-privileges`, cgroup limits and no direct network. Containers are not a
  security boundary for untrusted model code; production must use the
  Firecracker runtime or an equivalent microVM.
- Provider secrets never enter computer images; inject placeholders and proxy
  credentials from the host.

## Egress and data

- Keep Selkies, computerd, PostgreSQL, Redis and S3 on private networks.
- Restrict worker egress to approved model/MCP endpoints; block link-local and
  metadata addresses.
- Builder domain verification only queries the configured DNS-over-HTTPS
  endpoint for public hostnames; it never fetches the user-supplied website.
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
