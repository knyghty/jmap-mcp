from __future__ import annotations

import base64
import imaplib
import json
import os
import subprocess
import time
import urllib.request
from contextlib import asynccontextmanager
from pathlib import Path
from typing import TYPE_CHECKING, Any

import pytest
from mcp import ClientSession, StdioServerParameters
from mcp.client.stdio import stdio_client
from mcp.types import TextContent

if TYPE_CHECKING:
    from collections.abc import AsyncGenerator, AsyncIterator, Iterator

ROOT = Path(__file__).resolve().parents[2]
CONTAINER = "jmap-mcp-test-cyrus"
IMAGE = (
    "ghcr.io/cyrusimap/cyrus-docker-test-server"
    "@sha256:41454bbd1501a1400f318b03d80cd49269ebf706b607182817d1677c1a923325"
)
URL = "http://localhost:8080"
USER = "user1"
PASSWORD = "x"  # noqa: S105
IMAP_PORT = 8143


def docker(*args: str) -> None:
    subprocess.run(["docker", *args], check=True, capture_output=True)  # noqa: S603, S607


def ready() -> bool:
    request = urllib.request.Request(f"{URL}/.well-known/jmap", headers=auth_header())  # noqa: S310
    try:
        with urllib.request.urlopen(request) as response:  # noqa: S310
            return response.status == 200  # noqa: PLR2004
    except OSError:
        return False


def auth_header() -> dict[str, str]:
    token = base64.b64encode(f"{USER}:{PASSWORD}".encode()).decode()
    return {"Authorization": f"Basic {token}"}


@pytest.fixture(scope="session")
def cyrus() -> Iterator[None]:
    subprocess.run(["docker", "rm", "-f", CONTAINER], check=False, capture_output=True)  # noqa: S603, S607
    ports = [flag for port in (8080, IMAP_PORT) for flag in ("-p", f"{port}:{port}")]
    docker("run", "-d", "--name", CONTAINER, *ports, IMAGE)
    deadline = time.monotonic() + 120
    while not ready():
        assert time.monotonic() < deadline, "Cyrus did not start"
        time.sleep(1)
    yield
    if not os.environ.get("JMAP_MCP_KEEP_SERVER"):
        docker("rm", "-f", CONTAINER)


@pytest.fixture
def anyio_backend() -> str:
    return "asyncio"


class ToolError(Exception):
    pass


class Mcp:
    def __init__(self, session: ClientSession) -> None:
        self.session = session

    async def call(self, name: str, arguments: dict[str, Any] | None = None) -> Any:  # noqa: ANN401
        result = await self.session.call_tool(name, arguments or {})
        text = " ".join(c.text for c in result.content if isinstance(c, TextContent))
        if result.is_error:
            raise ToolError(text)
        return result.structured_content or json.loads(text)


@asynccontextmanager
async def connect() -> AsyncGenerator[Mcp]:
    binary = os.environ.get("JMAP_MCP_BIN", str(ROOT / "target" / "debug" / "jmap-mcp"))
    parameters = StdioServerParameters(
        command=binary,
        env={
            "JMAP_MCP_URL": URL,
            "JMAP_MCP_USERNAME": USER,
            "JMAP_MCP_PASSWORD": PASSWORD,
            "JMAP_MCP_LOG": "warn",
        },
    )
    async with stdio_client(parameters) as (read, write), ClientSession(read, write) as session:
        await session.initialize()
        yield Mcp(session)


@pytest.fixture
async def user1(cyrus: None) -> AsyncIterator[Mcp]:  # noqa: ARG001
    async with connect() as client:
        yield client


@pytest.fixture
def imap(cyrus: None) -> Iterator[imaplib.IMAP4]:  # noqa: ARG001
    connection = imaplib.IMAP4("127.0.0.1", IMAP_PORT)
    connection.login(USER, PASSWORD)
    yield connection
    connection.logout()


def dav(method: str, path: str, body: str = "") -> str:
    request = urllib.request.Request(  # noqa: S310
        f"{URL}{path}",
        data=body.encode(),
        method=method,
        headers=auth_header() | {"Content-Type": "application/xml", "Depth": "1"},
    )
    with urllib.request.urlopen(request) as response:  # noqa: S310
        return response.read().decode()
