from __future__ import annotations

import json
import os
import socket
import subprocess
import urllib.error
import urllib.parse
import urllib.request
from typing import TYPE_CHECKING, Any

import anyio
import httpx2
import pytest
import stalwart
from conftest import Mcp, binary
from mcp import ClientSession
from mcp.client.streamable_http import streamable_http_client

if TYPE_CHECKING:
    from collections.abc import Iterator

pytestmark = pytest.mark.anyio

FORM = "application/x-www-form-urlencoded"
UNAUTHORIZED = 401
FORBIDDEN = 403
MISDIRECTED = (400, 403, 421)


def call(url: str, data: bytes | None = None, headers: dict[str, str] | None = None) -> Any:  # noqa: ANN401
    request = urllib.request.Request(url, data=data, headers=headers or {})  # noqa: S310
    with urllib.request.urlopen(request, context=stalwart.insecure_context()) as response:  # noqa: S310
        return json.loads(response.read())


def register(server: stalwart.Server, name: str) -> str:
    client = call(
        f"{server.url}/auth/register",
        json.dumps(
            {
                "client_name": name,
                "redirect_uris": ["http://127.0.0.1:9/callback"],
                "grant_types": [
                    "authorization_code",
                    "refresh_token",
                    "urn:ietf:params:oauth:grant-type:device_code",
                ],
                "token_endpoint_auth_method": "none",
            }
        ).encode(),
        {"Content-Type": "application/json"},
    )
    return str(client["client_id"])


def access_token(server: stalwart.Server, client_id: str, user: str, resource: str) -> str:
    """Run the device flow, approving it with the user's password."""
    fields = {"client_id": client_id, "resource": resource}
    device = call(
        f"{server.url}/auth/device", urllib.parse.urlencode(fields).encode(), {"Content-Type": FORM}
    )
    account = server.users[user]
    approval = {
        "type": "authDevice",
        "accountName": account.address,
        "accountSecret": account.password,
        "code": str(device["user_code"]),
        "consent": True,
    }
    call(
        f"{server.url}/api/auth",
        json.dumps(approval).encode(),
        {"Content-Type": "application/json"},
    )
    grant = {
        **fields,
        "grant_type": "urn:ietf:params:oauth:grant-type:device_code",
        "device_code": str(device["device_code"]),
    }
    token = call(
        f"{server.url}/auth/token", urllib.parse.urlencode(grant).encode(), {"Content-Type": FORM}
    )
    return str(token["access_token"])


def status(url: str, headers: dict[str, str]) -> tuple[int, str]:
    body = json.dumps({"jsonrpc": "2.0", "id": 1, "method": "ping"}).encode()
    request = urllib.request.Request(  # noqa: S310
        url,
        data=body,
        headers={
            "Content-Type": "application/json",
            "Accept": "application/json, text/event-stream",
            **headers,
        },
    )
    try:
        with urllib.request.urlopen(request) as response:  # noqa: S310
            return response.status, ""
    except urllib.error.HTTPError as error:
        return error.code, error.headers.get("WWW-Authenticate", "")


class Endpoint:
    def __init__(self, server: stalwart.Server, port: int, allowed: str, other: str) -> None:
        self.server = server
        self.origin = f"http://127.0.0.1:{port}"
        self.url = f"{self.origin}/mcp"
        self.allowed = allowed
        self.other = other


@pytest.fixture(scope="module")
def endpoint(server: stalwart.Server) -> Iterator[Endpoint]:
    allowed = register(server, "allowed")
    other = register(server, "other")
    with socket.socket() as probe:
        probe.bind(("127.0.0.1", 0))
        port = probe.getsockname()[1]
    found = Endpoint(server, port, allowed, other)
    alice = server.users["alice"]
    process = subprocess.Popen(  # noqa: S603
        [binary()],
        env={
            **os.environ,
            "JMAP_MCP_URL": server.url,
            "JMAP_MCP_USERNAME": alice.address,
            "JMAP_MCP_PASSWORD": alice.password,
            "JMAP_MCP_DANGER_ACCEPT_INVALID_CERTS": "true",
            "JMAP_MCP_LOG": "warn",
            "JMAP_MCP_HTTP_LISTEN": f"127.0.0.1:{port}",
            "JMAP_MCP_HTTP_RESOURCE": found.url,
            "JMAP_MCP_HTTP_AUTHORIZATION_SERVER": server.url,
            "JMAP_MCP_HTTP_ALLOWED_CLIENTS": allowed,
            "JMAP_MCP_HTTP_ALLOWED_USERS": alice.address,
        },
    )
    try:
        stalwart.wait_until(lambda: socket.socket().connect_ex(("127.0.0.1", port)) == 0)
        yield found
    finally:
        process.terminate()
        process.wait()


def test_publishes_resource_metadata(endpoint: Endpoint) -> None:
    metadata = call(f"{endpoint.origin}/.well-known/oauth-protected-resource/mcp")
    assert metadata == {
        "resource": endpoint.url,
        "authorization_servers": [endpoint.server.url],
        "bearer_methods_supported": ["header"],
    }


def test_refuses_bad_tokens(endpoint: Endpoint) -> None:
    server = endpoint.server
    missing, challenge = status(endpoint.url, {})
    assert missing == UNAUTHORIZED
    assert f'resource_metadata="{endpoint.origin}/.well-known/' in challenge
    assert status(endpoint.url, {"Authorization": "Bearer junk"})[0] == UNAUTHORIZED
    other = access_token(server, endpoint.other, "alice", endpoint.url)
    assert status(endpoint.url, {"Authorization": f"Bearer {other}"})[0] == FORBIDDEN
    bob = access_token(server, endpoint.allowed, "bob", endpoint.url)
    assert status(endpoint.url, {"Authorization": f"Bearer {bob}"})[0] == FORBIDDEN
    alice = access_token(server, endpoint.allowed, "alice", endpoint.url)
    headers = {"Authorization": f"Bearer {alice}", "Host": "evil.example"}
    assert status(endpoint.url, headers)[0] in MISDIRECTED


async def test_serves_mcp_to_an_allowed_token(endpoint: Endpoint) -> None:
    token = access_token(endpoint.server, endpoint.allowed, "alice", endpoint.url)
    http = httpx2.AsyncClient(headers={"Authorization": f"Bearer {token}"})
    async with (
        http,
        streamable_http_client(endpoint.url, http_client=http) as (read, write),
        ClientSession(read, write) as session,
    ):
        await session.initialize()
        client = Mcp(session)
        with anyio.fail_after(30):
            mailboxes = await client.call("list_mailboxes")
        assert any(box["role"] == "inbox" for box in mailboxes["mailboxes"])
