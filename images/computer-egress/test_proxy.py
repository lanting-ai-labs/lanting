import base64
import hashlib
import hmac
import json
import socket
import unittest
from unittest import mock

import proxy


class FakeResponse:
    def __init__(self, payload: bytes) -> None:
        self.payload = payload

    def __enter__(self) -> "FakeResponse":
        return self

    def __exit__(self, *_args: object) -> None:
        return None

    def read(self, _limit: int) -> bytes:
        return self.payload


def make_token(
    secret: bytes,
    computer_id: str,
    hosts: list[str],
    network_secrets: list[str] | None = None,
) -> str:
    payload = json.dumps(
        {
            "v": 1,
            "tenant_id": "00000000-0000-0000-0000-000000000001",
            "computer_id": computer_id,
            "allowed_hosts": hosts,
            "network_secrets": network_secrets or [],
        },
        separators=(",", ":"),
    ).encode()
    signature = hmac.new(secret, payload, hashlib.sha256).digest()
    encode = base64.urlsafe_b64encode
    return (
        encode(payload).decode().rstrip("=")
        + "."
        + encode(signature).decode().rstrip("=")
    )


class ProxyPolicyTests(unittest.TestCase):
    def setUp(self) -> None:
        self.secret = b"0123456789abcdef0123456789abcdef"
        proxy.POLICY_SECRET = self.secret
        proxy.ALLOWLIST = ["api.openai.com"]
        proxy.ALLOW_PRIVATE = False

    def test_allowlist_matches_exact_and_wildcard_hosts(self) -> None:
        self.assertTrue(proxy.allowed("api.openai.com", [".openai.com"]))
        self.assertTrue(proxy.allowed("api.github.com", ["*.github.com"]))
        self.assertFalse(proxy.allowed("github.com.evil.invalid", ["*.github.com"]))

    def test_signed_policy_is_bound_to_computer_and_secret(self) -> None:
        token = make_token(self.secret, "computer-1", [".github.com"])
        self.assertEqual(
            proxy.decode_policy(token, "computer-1"),
            [".github.com"],
        )
        self.assertIsNone(proxy.decode_policy(token, "computer-2"))
        self.assertIsNone(
            proxy.decode_policy(
                make_token(b"x" * 32, "computer-1", [".github.com"]),
                "computer-1",
            )
        )
        self.assertIsNone(proxy.decode_policy("not-a-token", "computer-1"))

    def test_proxy_authorization_selects_the_signed_policy(self) -> None:
        token = make_token(self.secret, "computer-1", ["api.github.com"])
        credentials = base64.b64encode(f"computer-1:{token}".encode()).decode()
        allowlist, authenticated, parsed_token, network_secrets = proxy.policy_from_headers(
            [f"Proxy-Authorization: Basic {credentials}".encode()]
        )
        self.assertTrue(authenticated)
        self.assertEqual(allowlist, ["api.github.com"])
        self.assertEqual(parsed_token, token)
        self.assertEqual(network_secrets, [])
        unauthenticated, authenticated, token, network_secrets = proxy.policy_from_headers(
            []
        )
        self.assertFalse(authenticated)
        self.assertEqual(unauthenticated, ["api.openai.com"])
        self.assertIsNone(token)
        self.assertEqual(network_secrets, [])

    def test_signed_policy_can_request_brokered_secret_names(self) -> None:
        token = make_token(
            self.secret,
            "computer-1",
            ["api.github.com"],
            ["API_KEY"],
        )
        claims = proxy.decode_policy_claims(token, "computer-1")
        self.assertIsNotNone(claims)
        self.assertEqual(claims["network_secrets"], ["API_KEY"])
        credentials = base64.b64encode(f"computer-1:{token}".encode()).decode()
        allowlist, authenticated, parsed_token, network_secrets = proxy.policy_from_headers(
            [f"Proxy-Authorization: Basic {credentials}".encode()]
        )
        self.assertTrue(authenticated)
        self.assertEqual(allowlist, ["api.github.com"])
        self.assertEqual(parsed_token, token)
        self.assertEqual(network_secrets, ["API_KEY"])

    def test_private_destinations_are_rejected_by_default(self) -> None:
        fake = [
            (
                socket.AF_INET,
                socket.SOCK_STREAM,
                socket.IPPROTO_TCP,
                "",
                ("127.0.0.1", 80),
            )
        ]
        with mock.patch.object(proxy.socket, "getaddrinfo", return_value=fake):
            with self.assertRaises(PermissionError):
                proxy.resolve_public("localhost", 80)
            proxy.ALLOW_PRIVATE = True
            self.assertEqual(proxy.resolve_public("localhost", 80), ["127.0.0.1"])

    def test_broker_values_are_cached_per_signed_token(self) -> None:
        proxy._CREDENTIAL_CACHE.clear()
        response = FakeResponse(json.dumps({"values": {"API_KEY": "secret"}}).encode())
        with mock.patch.object(
            proxy.urllib.request, "urlopen", return_value=response
        ) as urlopen:
            self.assertEqual(
                proxy.fetch_network_secrets("signed-token"),
                {"API_KEY": "secret"},
            )
            self.assertEqual(
                proxy.fetch_network_secrets("signed-token"),
                {"API_KEY": "secret"},
            )
            self.assertEqual(urlopen.call_count, 1)
            request = urlopen.call_args.args[0]
            self.assertEqual(
                request.get_header("Authorization"),
                f"Bearer {self.secret.decode()}",
            )


if __name__ == "__main__":
    unittest.main()
