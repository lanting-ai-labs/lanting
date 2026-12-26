#!/usr/bin/env python3
"""Allowlisted HTTP/HTTPS egress proxy with placeholder substitution.

The computer container only joins an internal Docker network. This process is
the sole member that also joins the external network, so model-generated code
cannot bypass the allowlist. Placeholder values in plain HTTP headers are
replaced here; HTTPS CONNECT is allowlisted but remains end-to-end encrypted,
so secret-bearing HTTPS calls should target an allowlisted credential broker.
"""

from __future__ import annotations

import asyncio
import json
import os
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


def allowed(host: str) -> bool:
    host = host.lower().rstrip(".")
    for pattern in ALLOWLIST:
        if pattern == host:
            return True
        if pattern.startswith("*.") and host.endswith(pattern[1:]):
            return True
        if pattern.startswith(".") and host.endswith(pattern):
            return True
    return False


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


async def handle(reader: asyncio.StreamReader, writer: asyncio.StreamWriter) -> None:
    try:
        parsed = await read_head(reader)
        if not parsed:
            return
        request_line, headers = parsed
        method, target, version = request_line.decode("latin1").split(" ", 2)
        if method.upper() == "CONNECT":
            host, _, port_text = target.rpartition(":")
            port = int(port_text or "443")
            if not allowed(host):
                writer.write(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n")
                await writer.drain()
                return
            upstream_reader, upstream_writer = await asyncio.open_connection(host, port)
            writer.write(b"HTTP/1.1 200 Connection Established\r\n\r\n")
            await writer.drain()
            await asyncio.gather(
                pipe(reader, upstream_writer),
                pipe(upstream_reader, writer),
            )
            return

        parsed_url = urlsplit(target)
        host = parsed_url.hostname or ""
        if not allowed(host):
            writer.write(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n")
            await writer.drain()
            return
        port = parsed_url.port or (443 if parsed_url.scheme == "https" else 80)
        path = parsed_url.path or "/"
        if parsed_url.query:
            path += "?" + parsed_url.query

        replaced: list[bytes] = []
        for line in headers:
            for placeholder, secret in PLACEHOLDERS.items():
                line = line.replace(placeholder.encode(), secret.encode())
            replaced.append(line)
        replaced.append(f"Host: {host}".encode())
        upstream_reader, upstream_writer = await asyncio.open_connection(host, port)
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
    if not ALLOWLIST:
        raise SystemExit("LANTING_EGRESS_ALLOWLIST must name at least one host")
    server = await asyncio.start_server(handle, HOST, PORT)
    async with server:
        await server.serve_forever()


if __name__ == "__main__":
    asyncio.run(main())
