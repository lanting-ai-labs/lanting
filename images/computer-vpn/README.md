# Computer VPN egress sidecar

This image runs a per-computer WireGuard tunnel and the same signed-policy
HTTP proxy used by `computer-egress`. The runtime creates one sidecar per VPN
environment, connects it to the internal computer network and points that
computer's `HTTP_PROXY`/`HTTPS_PROXY` at `lanting-vpn-<computer-id>:3128`.

Build from the repository root:

```bash
docker build -f images/computer-vpn/Dockerfile -t lanting-vpn:local .
```

The runtime passes the WireGuard configuration only through
`LANTING_WIREGUARD_CONFIG_B64`; it is never placed in the workload container.
The sidecar requires `/dev/net/tun`, `NET_ADMIN`, and a shared
`LANTING_EGRESS_POLICY_SECRET`. It keeps the policy proxy in front of the
tunnel so model-generated code cannot bypass `allowed_hosts`.
