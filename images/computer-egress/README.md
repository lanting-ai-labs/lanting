# Computer egress proxy

This proxy is the only computer-side process with external network access.

```bash
docker network create --internal lanting-internal
docker build -t lanting-egress:local images/computer-egress
docker run -d --name lanting-egress \
  --network bridge \
  -e LANTING_EGRESS_ALLOWLIST='api.openai.com,.github.com' \
  -e LANTING_EGRESS_POLICY_SECRET="$(openssl rand -hex 32)" \
  -e LANTING_CREDENTIAL_BROKER_URL='http://server:8080/internal/egress/credentials' \
  -e LANTING_EGRESS_PLACEHOLDERS='{"placeholder:provider-key":"replace-me"}' \
  lanting-egress:local
docker network connect lanting-internal lanting-egress
```

Set `LANTING_COMPUTER_EGRESS_NETWORK=lanting-internal` and the same
`LANTING_EGRESS_POLICY_SECRET` for the gateway/runtime. The runtime then attaches
computers only to that internal network and points `HTTP_PROXY`/`HTTPS_PROXY`
at `LANTING_COMPUTER_EGRESS_PROXY_URL` (default `http://lanting-egress:3128`).

Environment profiles with `allowed_hosts` receive a per-computer signed proxy
credential. The token is bound to the computer ID and cannot be edited by the
container to add hosts. Requests without a signed token keep using
`LANTING_EGRESS_ALLOWLIST` for backwards compatibility.

`network_secrets` names are exposed to the container only as
`NAME=placeholder:NAME`. On a plain HTTP request containing that placeholder,
the proxy posts the signed policy token to
`LANTING_CREDENTIAL_BROKER_URL` (default
`http://server:8080/internal/egress/credentials`) with
`Authorization: Bearer $LANTING_EGRESS_POLICY_SECRET`, caches the returned
values for 60 seconds and replaces matching header values before forwarding.
The gateway resolves only secrets owned by the computer's user and never
returns plaintext to the container; the container sees only the signed token
and placeholder. HTTPS `CONNECT` remains encrypted, so it cannot rewrite
headers; use an allowlisted credential-broker endpoint for HTTPS.

The proxy rejects destinations that resolve to loopback, private, link-local,
reserved or multicast addresses. Set `LANTING_EGRESS_ALLOW_PRIVATE=true` only
for a trusted private deployment that explicitly needs internal destinations.

Plain HTTP headers have placeholder values replaced by the real secret before
forwarding. HTTPS `CONNECT` is host-allowlisted but stays end-to-end encrypted,
so use a dedicated allowlisted credential-broker endpoint for secret-bearing
HTTPS traffic. Never put real credentials in the computer container.
