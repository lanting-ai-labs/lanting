# Production deployment

The Helm chart lives at `deploy/helm/lanting` and renders separate API and
worker deployments. Supply secrets out-of-band; do not commit real keys.

```bash
helm upgrade --install lanting deploy/helm/lanting \
  --set config.databaseUrl="$LANTING_DATABASE_URL" \
  --set secrets.masterKey="$LANTING_MASTER_KEY" \
  --set config.oidcIssuer="$LANTING_OIDC_ISSUER"
```

Run PostgreSQL with pgvector, Redis and S3-compatible storage as managed
services. Apply all SQL migrations in filename order with a dedicated
`lanting_owner` migration job; application pods connect as `lanting_app`.

## Production gates

- Put TLS and OIDC in front of the API; disable the dev bearer token.
- Restrict egress and mount provider credentials through a proxy, never into
  computer containers.
- Replace the Docker runtime with the microVM runtime before executing
  untrusted model-generated code.
- Set `LANTING_COMPUTER_RUNTIME=microvm`, point `LANTING_FIRECRACKER_BIN`,
  `LANTING_FIRECRACKER_KERNEL`, `LANTING_FIRECRACKER_ROOTFS` and
  `LANTING_FIRECRACKER_WORKDIR` at provisioned host assets, and pre-create a
  writable workspace image per computer.
- Enable audit-log shipping and retention before exposing the service.
- Build and sign NSH artifacts in CI; keep signing keys outside the repository.
- Set `LANTING_STREAM_URL` to the Selkies sidecar WebSocket service; the
  gateway exposes it as `/computers/{id}/stream` with the same bearer/PAT
  authentication boundary.
- Validate desktop/web/mobile packages and stream fallback on real devices.
