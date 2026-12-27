# Local Zitadel

Start the optional OIDC stack:

```bash
docker compose -f deploy/docker-compose.yml --profile sso up -d
```

Zitadel listens on `http://localhost:8081`. Create a Web application with
Authorization Code + PKCE and an API application/audience named `lanting`.
Configure a Zitadel Action on the access-token flow so tokens carry:

- `sub`: stable user subject (required)
- `email`: invited user email (required for invitation redemption)
- `name`: display name (optional)
- `tenant_id`: lanting tenant UUID (required for multi-tenant installs; a
  single-tenant install may use `LANTING_DEFAULT_TENANT_ID`)

Do **not** use `space_id` or `role` token claims as authorization state. Lanting
resolves the active space from `X-Lanting-Space` and the role from database
membership on every request.

Then point the server at the instance:

```bash
export LANTING_OIDC_ISSUER='http://localhost:8081'
export LANTING_OIDC_AUDIENCE='lanting'
export LANTING_OIDC_CLIENT_ID='lanting-client'
# Required only for single-tenant installs without a tenant_id claim:
export LANTING_DEFAULT_TENANT_ID='00000000-0000-0000-0000-000000000000'
# Optional when the provider does not expose standard discovery:
export LANTING_OIDC_JWKS_URL='http://localhost:8081/oauth/v2/keys'
```

The credentials and master key in `docker-compose.yml` are local placeholders
only.
