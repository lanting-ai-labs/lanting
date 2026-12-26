# Computer egress proxy

This proxy is the only computer-side process with external network access.

```bash
docker network create --internal lanting-internal
docker build -t lanting-egress:local images/computer-egress
docker run -d --name lanting-egress \
  --network bridge \
  -e LANTING_EGRESS_ALLOWLIST='api.openai.com,.github.com' \
  -e LANTING_EGRESS_PLACEHOLDERS='{"placeholder:provider-key":"replace-me"}' \
  lanting-egress:local
docker network connect lanting-internal lanting-egress
```

Set `LANTING_COMPUTER_EGRESS_NETWORK=lanting-internal` for `lanting-computer`.
The runtime then attaches computers only to that internal network and points
`HTTP_PROXY`/`HTTPS_PROXY` at `lanting-egress:3128`.

Plain HTTP headers have placeholder values replaced by the real secret before
forwarding. HTTPS `CONNECT` is host-allowlisted but stays end-to-end encrypted,
so use a dedicated allowlisted credential-broker endpoint for secret-bearing
HTTPS traffic. Never put real credentials in the computer container.
