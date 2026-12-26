# Local Zitadel

Start the optional OIDC stack:

```bash
docker compose -f deploy/docker-compose.yml --profile sso up -d
```

Zitadel listens on `http://localhost:8081`. Create a Web application with
Authorization Code + PKCE and an API application/audience named `lanting`.
Configure a Zitadel Action on the access-token flow to add these claims:

- `tenant_id`: the lanting tenant UUID
- `space_id`: the lanting space UUID
- `role`: `owner`, `admin`, `member`, or `viewer`

Then point the server at the instance:

```bash
export LANTING_OIDC_ISSUER='http://localhost:8081'
export LANTING_OIDC_AUDIENCE='lanting'
# Optional when the provider does not expose standard discovery:
export LANTING_OIDC_JWKS_URL='http://localhost:8081/oauth/v2/keys'
```

The credentials and master key in `docker-compose.yml` are local placeholders
only.
