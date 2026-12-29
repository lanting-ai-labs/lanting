#!/usr/bin/env python3
"""Allowlisted HTTP/HTTPS egress proxy with signed per-computer policies.

The computer container only joins an internal Docker network. This process is
the sole member that also joins the external network, so model-generated code
cannot bypass the allowlist. Requests carrying a signed proxy token use that
token's host allowlist; unauthenticated requests use the deployment-wide
allowlist for backwards compatibility.
"""

from __future__ import annotations

import asyncio
import base64
import binascii
import hashlib
import hmac
import ipaddress
import json
import os
import socket
import time
import urllib.error
import urllib.request
from urllib.parse import urlsplit

HOST = os.environ.get("LANTING_EGRESS_BIND", "0.0.0.0")
PORT = int(os.environ.get("LANTING_EGRESS_PORT", "3128"))
ALLOWLIST = [
    item.strip().lower()
    for item in os.environ.get("LANTING_EGRESS_ALLOWLIST", "").split(",")
    if item.strip()
]
PLACEHOLDERS: dict[str, str] = json.loads(
    os.environ.get("LANTING_EGRESS_PLACEHOLDERS", "{}")
)
POLICY_SECRET = os.environ.get("LANTING_EGRESS_POLICY_SECRET", "").encode()
ALLOW_PRIVATE = os.environ.get("LANTING_EGRESS_ALLOW_PRIVATE", "").lower() in {
    "1",
    "true",
    "yes",
}
MAX_POLICY_HOSTS = 64
MIN_POLICY_SECRET_BYTES = 32
CREDENTIAL_BROKER_URL = os.environ.get(
    "LANTING_CREDENTIAL_BROKER_URL",
    "http://server:8080/internal/egress/credentials",
)
CREDENTIAL_CACHE_SECONDS = 60
_CREDENTIAL_CACHE: dict[str, tuple[float, dict[str, str]]] = {}


def allowed(host: str, allowlist: list[str] | None = None) -> bool:
    host = host.lower().rstrip(".")
    patterns = ALLOWLIST if allowlist is None else allowlist
    for pattern in patterns:
        if pattern == host:
            return True
        if pattern.startswith("*.") and host.endswith(pattern[1:]):
            return True
        if pattern.startswith(".") and host.endswith(pattern):
            return True
    return False


def decode_policy_claims(
    token: str, expected_computer_id: str
) -> dict[str, object] | None:
    if len(POLICY_SECRET) < MIN_POLICY_SECRET_BYTES:
        return None
    try:
        payload_text, signature_text = token.split(".", 1)
        payload = base64.urlsafe_b64decode(payload_text + "=" * (-len(payload_text) % 4))
        signature = base64.urlsafe_b64decode(
            signature_text + "=" * (-len(signature_text) % 4)
        )
    except (binascii.Error, ValueError, TypeError):
        return None
    expected = hmac.new(POLICY_SECRET, payload, hashlib.sha256).digest()
    if not hmac.compare_digest(signature, expected):
        return None
    try:
        claims = json.loads(payload)
    except (UnicodeDecodeError, json.JSONDecodeError):
        return None
    if (
        not isinstance(claims, dict)
        or claims.get("v") != 1
        or claims.get("computer_id") != expected_computer_id
    ):
        return None
    hosts = claims.get("allowed_hosts")
    network_secrets = claims.get("network_secrets", [])
    if (
        not isinstance(hosts, list)
        or len(hosts) > MAX_POLICY_HOSTS
        or any(not isinstance(host, str) or not host for host in hosts)
        or not isinstance(network_secrets, list)
        or len(network_secrets) > 32
        or any(not isinstance(name, str) or not name for name in network_secrets)
    ):
        return None
    return {
        "allowed_hosts": [
            host.strip().lower().rstrip(".") for host in hosts
        ],
        "network_secrets": list(network_secrets),
    }


def decode_policy(token: str, expected_computer_id: str) -> list[str] | None:
    claims = decode_policy_claims(token, expected_computer_id)
    return claims["allowed_hosts"] if claims is not None else None


def policy_from_headers(
    headers: list[bytes],
) -> tuple[list[str] | None, bool, str | None, list[str]]:
    auth_line = next(
        (
            line
            for line in headers
            if line.lower().startswith(b"proxy-authorization:")
        ),
        None,
    )
    if auth_line is None:
        return ALLOWLIST, False, None, []
    value = auth_line.split(b":", 1)[1].strip()
    if not value.lower().startswith(b"basic "):
        return None, True, None, []
    try:
        decoded = base64.b64decode(value[6:].strip(), validate=True).decode("utf-8")
        computer_id, token = decoded.split(":", 1)
    except (binascii.Error, ValueError, UnicodeDecodeError):
        return None, True, None, []
    claims = decode_policy_claims(token, computer_id)
    if claims is None:
        return None, True, None, []
    hosts = claims["allowed_hosts"] or ALLOWLIST
    return hosts, True, token, claims["network_secrets"]


def fetch_network_secrets(token: str) -> dict[str, str]:
    now = time.monotonic()
    cached = _CREDENTIAL_CACHE.get(token)
    if cached is not None and cached[0] > now:
        return cached[1]
    request = urllib.request.Request(
        CREDENTIAL_BROKER_URL,
        data=json.dumps({"token": token}).encode(),
        headers={
            "Content-Type": "application/json",
            "Authorization": f"Bearer {POLICY_SECRET.decode('utf-8')}",
        },
        method="POST",
    )
    try:
        with urllib.request.urlopen(request, timeout=3) as response:
            body = response.read(600_000)
    except (urllib.error.URLError, TimeoutError, ValueError) as exc:
        raise ConnectionError("credential broker unavailable") from exc
    try:
        payload = json.loads(body)
    except (UnicodeDecodeError, json.JSONDecodeError) as exc:
        raise ConnectionError("credential broker returned invalid JSON") from exc
    values = payload.get("values") if isinstance(payload, dict) else None
    if (
        not isinstance(values, dict)
        or len(values) > 32
        or any(
            not isinstance(name, str) or not isinstance(value, str)
            for name, value in values.items()
        )
    ):
        raise ConnectionError("credential broker returned invalid values")
    if len(_CREDENTIAL_CACHE) >= 256:
        _CREDENTIAL_CACHE.clear()
    _CREDENTIAL_CACHE[token] = (now + CREDENTIAL_CACHE_SECONDS, values)
    return values


def resolve_public(host: str, port: int) -> list[str]:
    try:
        addresses = socket.getaddrinfo(host, port, type=socket.SOCK_STREAM)
    except socket.gaierror as exc:
        raise ConnectionError(f"could not resolve {host}") from exc
    resolved: list[str] = []
    for _family, _type, _proto, _canonname, sockaddr in addresses:
        address = sockaddr[0]
        ip = ipaddress.ip_address(address)
        if not ALLOW_PRIVATE and not ip.is_global:
            raise PermissionError(f"{host} resolves to a non-public address")
        if address not in resolved:
            resolved.append(address)
    if not resolved:
        raise ConnectionError(f"no addresses for {host}")
    return resolved


async def connect_public(
    host: str, port: int
) -> tuple[asyncio.StreamReader, asyncio.StreamWriter]:
    addresses = resolve_public(host, port)
    last_error: OSError | None = None
    for address in addresses:
        try:
            return await asyncio.open_connection(address, port)
        except OSError as exc:
            last_error = exc
    raise ConnectionError(f"could not connect to {host}") from last_error


async def pipe(reader: asyncio.StreamReader, writer: asyncio.StreamWriter) -> None:
    try:
        while data := await reader.read(65_536):
            writer.write(data)
            await writer.drain()
    except (ConnectionError, asyncio.CancelledError):
        pass
    finally:
        writer.close()


async def read_head(reader: asyncio.StreamReader) -> tuple[bytes, list[bytes]] | None:
    head = await reader.readuntil(b"\r\n\r\n")
    lines = head.split(b"\r\n")
    return lines[0], lines[1:-2]


async def reject(
    writer: asyncio.StreamWriter, status: str, extra_headers: str = ""
) -> None:
    writer.write(
        f"HTTP/1.1 {status}\r\n{extra_headers}Content-Length: 0\r\n\r\n".encode()
    )
    await writer.drain()
    writer.close()


async def handle(reader: asyncio.StreamReader, writer: asyncio.StreamWriter) -> None:
    try:
        parsed = await read_head(reader)
        if not parsed:
            return
        request_line, headers = parsed
        method, target, version = request_line.decode("latin1").split(" ", 2)
        allowlist, _authenticated, token, network_secrets = policy_from_headers(headers)
        if allowlist is None:
            await reject(
                writer,
                "407 Proxy Authentication Required",
                'Proxy-Authenticate: Basic realm="lanting"\r\n',
            )
            return
        if method.upper() == "CONNECT":
            host, _, port_text = target.rpartition(":")
            host = host.strip("[]")
            port = int(port_text or "443")
            if not allowed(host, allowlist):
                await reject(writer, "403 Forbidden")
                return
            try:
                upstream_reader, upstream_writer = await connect_public(host, port)
            except PermissionError:
                await reject(writer, "403 Forbidden")
                return
            except (ConnectionError, OSError):
                await reject(writer, "502 Bad Gateway")
                return
            writer.write(b"HTTP/1.1 200 Connection Established\r\n\r\n")
            await writer.drain()
            await asyncio.gather(
                pipe(reader, upstream_writer),
                pipe(upstream_reader, writer),
            )
            return

        parsed_url = urlsplit(target)
        host = parsed_url.hostname or ""
        if not host:
            host_header = next(
                (
                    line.split(b":", 1)[1].strip().decode("latin1")
                    for line in headers
                    if line.lower().startswith(b"host:")
                ),
                "",
            )
            host = urlsplit(f"//{host_header}").hostname or ""
        if not allowed(host, allowlist):
            await reject(writer, "403 Forbidden")
            return
        port = parsed_url.port or (443 if parsed_url.scheme == "https" else 80)
        path = parsed_url.path or "/"
        if parsed_url.query:
            path += "?" + parsed_url.query

        placeholders = dict(PLACEHOLDERS)
        if network_secrets:
            needed = [
                name
                for name in network_secrets
                if any(f"placeholder:{name}".encode() in line for line in headers)
            ]
            if needed:
                if token is None:
                    await reject(writer, "407 Proxy Authentication Required")
                    return
                try:
                    values = await asyncio.to_thread(fetch_network_secrets, token)
                except ConnectionError:
                    await reject(writer, "502 Bad Gateway")
                    return
                for name in needed:
                    value = values.get(name)
                    if value is None:
                        await reject(writer, "502 Bad Gateway")
                        return
                    placeholders[f"placeholder:{name}"] = value

        replaced: list[bytes] = []
        for line in headers:
            if line.lower().startswith((b"proxy-authorization:", b"proxy-connection:")):
                continue
            for placeholder, secret in placeholders.items():
                line = line.replace(placeholder.encode(), secret.encode())
            replaced.append(line)
        replaced.append(f"Host: {host}".encode())
        try:
            upstream_reader, upstream_writer = await connect_public(host, port)
        except PermissionError:
            await reject(writer, "403 Forbidden")
            return
        except (ConnectionError, OSError):
            await reject(writer, "502 Bad Gateway")
            return
        upstream_writer.write(
            f"{method} {path} {version}\r\n".encode()
            + b"\r\n".join(replaced)
            + b"\r\n\r\n"
        )
        await upstream_writer.drain()
        await asyncio.gather(pipe(reader, upstream_writer), pipe(upstream_reader, writer))
    except (asyncio.IncompleteReadError, ValueError, ConnectionError):
        writer.close()


async def main() -> None:
    if not ALLOWLIST and len(POLICY_SECRET) < MIN_POLICY_SECRET_BYTES:
        raise SystemExit(
            "set LANTING_EGRESS_ALLOWLIST or LANTING_EGRESS_POLICY_SECRET"
        )
    if POLICY_SECRET and len(POLICY_SECRET) < MIN_POLICY_SECRET_BYTES:
        raise SystemExit(
            f"LANTING_EGRESS_POLICY_SECRET must contain at least {MIN_POLICY_SECRET_BYTES} bytes"
        )
    server = await asyncio.start_server(handle, HOST, PORT)
    async with server:
        await server.serve_forever()


if __name__ == "__main__":
    asyncio.run(main())
