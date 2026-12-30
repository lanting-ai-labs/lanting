# Production deployment

For a single-node installation, start with
[`docs/selfhosting.md`](selfhosting.md). The Helm chart remains the Kubernetes
option and uses the same application image.

The Helm chart lives at `deploy/helm/lanting` and renders separate API and
worker deployments. Supply secrets out-of-band; do not commit real keys.

```bash
helm upgrade --install lanting deploy/helm/lanting \
  --set config.databaseUrl="$LANTING_DATABASE_URL" \
  --set secrets.masterKey="$LANTING_MASTER_KEY" \
  --set config.oidcIssuer="$LANTING_OIDC_ISSUER" \
  --set config.workerTenantIds="tenant-a-uuid,tenant-b-uuid" \
  --set migrations.enabled=true \
  --set migrations.databaseUrl="$LANTING_MIGRATION_DATABASE_URL" \
  --set bootstrap.enabled=true \
  --set bootstrap.tenantId="tenant-a-uuid" \
  --set bootstrap.ownerEmail="owner@example.invalid"
```

Run PostgreSQL with pgvector, Redis and S3-compatible storage as managed
services. `migrations.enabled` installs a Helm pre-install/pre-upgrade Job that
runs `lanting-migrate` with the privileged migration URL; application pods
connect as `lanting_app`. `bootstrap.enabled` runs `lanting-bootstrap` once
after install and prints the owner invitation token in its Pod log. Disable the
bootstrap value after the first install.

Because the application role is subject to row level security, the worker
cannot discover tenants by scanning global tables. Set
`config.workerTenantIds` to the comma-separated tenant UUIDs this deployment
serves. The worker rotates across that allowlist for both run claims and
document ingestion. Leave it empty only for the single-tenant local dev mode.

Model service keys and team/personal model configurations can be supplied
through the settings UI. Deployment-level fallbacks are
`secrets.openaiApiKey`, `secrets.anthropicApiKey`,
`secrets.geminiApiKey` and `secrets.openaiCompatApiKey`, with the matching
`config.*BaseUrl` overrides. `config.defaultProvider` selects the provider for
models outside the built-in catalogue.

SAML SSO is configured with `config.samlIdpMetadata` (inline XML) or
`config.samlIdpMetadataFile` (a path mounted into the server pod),
`config.samlEntityId`, `config.samlAcsUrl`, `config.samlDefaultTenantId` and
`secrets.samlSessionSecret` (at least 32 bytes). The email and display-name
attribute names default to `email` and `displayName` through
`config.samlEmailAttribute` and `config.samlDisplayNameAttribute`. Register the
SP metadata endpoint at `/auth/saml/metadata` with the IdP and send users to
`/auth/saml/login`.

## Client release and OTA

Release keys are generated outside the repository:

```bash
export LANTING_RELEASE_KEYS_DIR="$HOME/.config/lanting-release-keys"
scripts/bootstrap-release-keys.sh
```

The certificate covers `com.lanting.client` and `ai.lanting.skill-ui`. Build
artifacts on each host/toolchain (or use the unified
`.github/workflows/release.yml`):

```bash
export LANTING_NSH_RELEASE_KEY="$LANTING_RELEASE_KEYS_DIR/release.secret"
export LANTING_NSH_RELEASE_CERT="$LANTING_RELEASE_KEYS_DIR/release.cert"
export LANTING_NSH_ROOT_PUBLIC_KEY="$LANTING_RELEASE_KEYS_DIR/root.pub"
export LANTING_NSH_PUBLIC_KEY="$LANTING_RELEASE_KEYS_DIR/release.pub"
export LANTING_RELEASE_BASE_URL="https://github.com/lanting-ai-labs/lanting/releases/download/v1.0.0"

# On Linux:
scripts/build-client-release.sh web linux
# On macOS:
scripts/build-client-release.sh macos ios
# On Windows (Git Bash):
scripts/build-client-release.sh windows
# On an Android SDK/NDK host:
scripts/build-client-release.sh android
```

Web 目标启用了 `nsh-extra` 的 `speech` 模块，需要与 `nsh-extra 0.11.1` 匹配的
`wasm-bindgen-cli 0.2.131`：`cargo install wasm-bindgen-cli --version 0.2.131 --locked`。
容器镜像构建与统一发布流程的客户端 `web` job 已自动安装。

`build-client-release.sh` accepts `LANTING_CLIENT_VERSION` and
`LANTING_CLIENT_BUILD` overrides, packages with the Lanting icon/name, normalizes
release assets as `lanting-<version>-<os>-<arch>.*`, and builds signed
`lanting-<version>-<build>.nshpkg` + `latest.json` when release keys are
available. In CI each matrix job sets `LANTING_SKIP_MANIFEST=1`; the
`finalize-client-release.sh` job then runs once with all platform assets,
creates the cross-platform `latest.json`/`latest.json.sig`, extension feed zip,
`SHA256SUMS` and optional `SHA256SUMS.sig`. Secrets are never written into the
workspace. `scripts/publish-skill-extension.sh` can publish only the extension
feed. CI passes the public root/release keys to unsigned packaging jobs so
desktop and mobile bundles still embed updater trust roots without exposing the
release secret key.

### GitHub Release workflow

`.github/workflows/release.yml` is the single tag-driven release entry point.
Pushing a tag matching `vMAJOR.MINOR.PATCH[-prerelease]` builds and publishes:

- `lanting-<version>-server-linux-x86_64.tar.gz` with `lanting-server`,
  `lanting-worker`, `lanting-migrate`, `lanting-bootstrap`, and `computerd`.
- `ghcr.io/lanting-ai-labs/lanting` images tagged with the complete tag and
  version. Stable releases also update `latest`.
- Web, Linux, Windows, macOS, iOS, and Android client artifacts, OTA metadata,
  extension packages, and signatures when signing secrets are configured.
- A combined `SHA256SUMS`, optional `SHA256SUMS.sig`, and generated GitHub
  Release notes.

The container workflow and reusable client workflow no longer publish on tags
themselves. Both are invoked by the release coordinator so one tag produces one
consistent release. An existing tag can be rebuilt manually:

```bash
gh workflow run release.yml -f tag=v1.0.0
```

Manual runs first verify that the tag exists on `origin`, then check out that
exact tag. Reruns replace the release assets and regenerate checksums, so a
failed release can be repaired without creating a second tag.

A tag with a prerelease suffix never updates the container `latest` tag. A
stable tag is also published as a prerelease, without updating `latest`, when
the complete signed OTA feed or the iOS/Android release artifacts are missing.
Tag and manual builds use signing material when present. When the NSH release
key, iOS signing, or Android AAB signing is absent, the workflow builds
unsigned/ad-hoc artifacts and marks the GitHub Release as a prerelease.
macOS desktop and iOS builds share one Intel macOS job so universal desktop
builds and simulator archives run sequentially without competing for arm64
runner capacity.
Required/optional secrets:

- `LANTING_NSH_RELEASE_KEY`, `LANTING_NSH_RELEASE_CERT`,
  `LANTING_NSH_ROOT_PUBLIC_KEY`, `LANTING_NSH_PUBLIC_KEY` for signed OTA and
  extension packages.
- `LANTING_APPLE_P12_BASE64`, `LANTING_APPLE_P12_PASSWORD`,
  `LANTING_MACOS_SIGN_ID`, `LANTING_MACOS_PROFILE`, `LANTING_IOS_SIGN_ID`,
  `LANTING_IOS_PROFILE` for macOS/iOS signing.
- `LANTING_WINDOWS_PFX_BASE64`, `LANTING_WINDOWS_PFX_PASSWORD` for optional
  Windows MSIX signing.
- `LANTING_ANDROID_KEYSTORE_BASE64`, `LANTING_ANDROID_KEYSTORE_PASSWORD`,
  `LANTING_ANDROID_KEY_ALIAS` for Android release APK/AAB signing.
- `LANTING_RELEASE_SIGNING_KEY_BASE64` for optional OpenSSL
  `SHA256SUMS.sig`.

The publish job uploads `lanting-<version>-server-linux-x86_64.tar.gz`,
`lanting-<version>-cli-linux-x86_64.tar.gz`,
`lanting-<version>-cli-macos-universal.tar.gz`,
`lanting-<version>-cli-windows-x86_64.zip`, `lanting-<version>-web.zip`,
`lanting-<version>-linux-*`, `lanting-<version>-macos-*`,
`lanting-<version>-windows-*`, `lanting-<version>-ios-*`,
`lanting-<version>-android-*`, the extension feed zip, the signed app
`.nshpkg`, `latest.json(.sig)` and `SHA256SUMS(.sig)`.

## Desktop streaming

Build and publish the Selkies image separately:

```bash
docker build -t ghcr.io/lanting-ai-labs/lanting-desktop:2.3.1 images/computer-selkies
```

Keep its port private. Point `LANTING_STREAM_URL` at the sidecar WebSocket and
set the computer image to the Selkies image. Clients use
`/computers/{id}/desktop` directly on the web and inside NSH `WebView` on
desktop/mobile. The page selects WebCodecs when available and keeps JPEG frames
for older mobile WebViews.

## Evaluation and performance

Run the retrieval evaluation set against a seeded tenant:

```bash
LANTING_EVAL_TENANT_ID=... LANTING_EVAL_SPACE_ID=... \
  cargo run -p lanting-knowledge --bin eval
```

It prints JSON with Recall@K, MRR and p95 retrieval latency. Generate the
client/agent baseline with:

```bash
scripts/perf-baseline.sh
```

## Production gates

- Put TLS and OIDC in front of the API; disable the dev bearer token.
- Restrict egress and mount provider credentials through a proxy, never into
  computer containers.
- Replace the Docker runtime with the microVM runtime before executing
  untrusted model-generated code.
- Set `LANTING_COMPUTER_RUNTIME=microvm`, point `LANTING_FIRECRACKER_BIN`,
  `LANTING_FIRECRACKER_KERNEL`, `LANTING_FIRECRACKER_ROOTFS` and
  `LANTING_FIRECRACKER_WORKDIR` at provisioned host assets. The runtime creates
  and formats each sparse workspace ext4 image
  (`LANTING_FIRECRACKER_WORKSPACE_MB`, default 1024); the rootfs image must
  contain the guest init and `computerd`/Selkies processes. Host tap/egress
  wiring stays disabled until the deployment supplies an audited network policy.
- Enable audit-log shipping and retention before exposing the service.
- Keep `ffmpeg` and `ffprobe` available in the server image or point
  `LANTING_FFMPEG_BIN`/`LANTING_FFPROBE_BIN` at trusted binaries; video
  understanding caps uploads at 25 MiB and 10 minutes with per-command timeouts.
- Build and sign NSH artifacts in CI; keep signing keys outside the repository.
- Set `LANTING_STREAM_URL` to the Selkies sidecar WebSocket service; the
  gateway exposes it as `/computers/{id}/stream` with the same bearer/PAT
  authentication boundary.
- Validate desktop/web/mobile packages and stream fallback on real devices
  before a production rollout; automated headless coverage cannot replace
  device/GPU validation.
