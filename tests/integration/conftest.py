from __future__ import annotations

import base64
import imaplib
import json
import os
import re
import urllib.parse
import urllib.request
from contextlib import asynccontextmanager
from pathlib import Path
from typing import TYPE_CHECKING, Any

import anyio
import pytest
import stalwart
from mcp import ClientSession, StdioServerParameters
from mcp.client.stdio import stdio_client
from mcp.types import CallToolResult, TextContent

if TYPE_CHECKING:
    from collections.abc import AsyncGenerator, AsyncIterator, Iterator

    from mcp.client.session import ElicitationFnT

ROOT = Path(__file__).resolve().parents[2]
CONTAINER = "jmap-mcp-test-stalwart"
CALLED: set[str] = set()
LISTED: set[str] = set()


def binary() -> str:
    return os.environ.get("JMAP_MCP_BIN", str(ROOT / "target" / "debug" / "jmap-mcp"))


@pytest.fixture(scope="session")
def server() -> Iterator[stalwart.Server]:
    started = stalwart.start(CONTAINER, imap_port=10143, recovery_port=18080)
    yield started
    if not os.environ.get("JMAP_MCP_KEEP_SERVER"):
        stalwart.remove(CONTAINER)


@pytest.fixture
def anyio_backend() -> str:
    return "asyncio"


class Mcp:
    def __init__(self, session: ClientSession) -> None:
        self.session = session

    async def tools(self) -> set[str]:
        listed = {tool.name for tool in (await self.session.list_tools()).tools}
        LISTED.update(listed)
        return listed

    async def call_raw(self, name: str, arguments: dict[str, Any] | None = None) -> CallToolResult:
        result = await self.session.call_tool(name, arguments or {})
        if result.is_error:
            text = " ".join(c.text for c in result.content if isinstance(c, TextContent))
            raise ToolError(text)
        CALLED.add(name)
        return result

    async def call(self, name: str, arguments: dict[str, Any] | None = None) -> Any:  # noqa: ANN401
        result = await self.call_raw(name, arguments)
        if result.structured_content is not None:
            return result.structured_content
        first = result.content[0]
        assert isinstance(first, TextContent)
        return json.loads(first.text)


class ToolError(Exception):
    pass


def count(imap: imaplib.IMAP4, mailbox: str, criteria: str) -> int:
    status, _ = imap.select(f'"{mailbox}"', readonly=True)
    assert status == "OK", mailbox
    status, found = imap.search(None, criteria)
    assert status == "OK"
    assert isinstance(found[0], bytes)
    return len(found[0].split())


def dav(server: stalwart.Server, user: str, method: str, path: str, body: str = "") -> str:
    account = server.users[user]
    request = urllib.request.Request(  # noqa: S310
        f"{server.url}{path}", data=body.encode(), method=method
    )
    token = base64.b64encode(f"{account.address}:{account.password}".encode()).decode()
    request.add_header("Authorization", f"Basic {token}")
    request.add_header("Content-Type", "application/xml")
    request.add_header("Depth", "1")
    with urllib.request.urlopen(request, context=stalwart.insecure_context()) as response:  # noqa: S310
        return response.read().decode()


def dav_home(server: stalwart.Server, user: str, kind: str) -> str:
    return f"/dav/{kind}/{urllib.parse.quote(server.users[user].address)}/"


def dav_collections(server: stalwart.Server, user: str, kind: str) -> dict[str, str]:
    listing = dav(
        server,
        user,
        "PROPFIND",
        dav_home(server, user, kind),
        '<?xml version="1.0"?><d:propfind xmlns:d="DAV:"><d:prop><d:displayname/></d:prop>'
        "</d:propfind>",
    )
    found = re.findall(
        r"<D:href>([^<]+)</D:href>.*?<D:displayname>([^<]*)</D:displayname>", listing, re.DOTALL
    )
    return {name: href for href, name in found if href != dav_home(server, user, kind)}


def caldav_objects(server: stalwart.Server, user: str, collection: str) -> list[str]:
    report = dav(
        server,
        user,
        "REPORT",
        collection,
        '<?xml version="1.0"?><c:calendar-query xmlns:d="DAV:" '
        'xmlns:c="urn:ietf:params:xml:ns:caldav"><d:prop><c:calendar-data/></d:prop>'
        '<c:filter><c:comp-filter name="VCALENDAR"/></c:filter></c:calendar-query>',
    )
    found = re.findall(r"<!\[CDATA\[(.*?)\]\]>", report, re.DOTALL)
    return [data.replace("\r\n ", "") for data in found]


def carddav_objects(server: stalwart.Server, user: str, collection: str) -> list[str]:
    report = dav(
        server,
        user,
        "REPORT",
        collection,
        '<?xml version="1.0"?><c:addressbook-query xmlns:d="DAV:" '
        'xmlns:c="urn:ietf:params:xml:ns:carddav"><d:prop><c:address-data/></d:prop>'
        "</c:addressbook-query>",
    )
    found = re.findall(r"<!\[CDATA\[(.*?)\]\]>", report, re.DOTALL)
    return [data.replace("\r\n ", "") for data in found]


async def settle(imap: imaplib.IMAP4, mailbox: str, subject: str, expected: int) -> None:
    with anyio.fail_after(30):
        while True:
            if count(imap, mailbox, f'SUBJECT "{subject}"') == expected:
                return
            await anyio.sleep(0.5)


def special_use(imap: imaplib.IMAP4, flag: str) -> str:
    _, listed = imap.list()
    for line in listed:
        assert isinstance(line, bytes)
        decoded = line.decode()
        if flag in decoded:
            match = re.search(r'"([^"]+)"$|(\S+)$', decoded)
            assert match is not None
            return match.group(1) or match.group(2)
    msg = f"no mailbox has {flag}"
    raise AssertionError(msg)


@asynccontextmanager
async def connect(
    server: stalwart.Server,
    user: str,
    *flags: str,
    elicitation: ElicitationFnT | None = None,
) -> AsyncGenerator[Mcp]:
    account = server.users[user]
    parameters = StdioServerParameters(
        command=binary(),
        args=list(flags),
        env={
            "JMAP_MCP_URL": server.url,
            "JMAP_MCP_USERNAME": account.address,
            "JMAP_MCP_PASSWORD": account.password,
            "JMAP_MCP_DANGER_ACCEPT_INVALID_CERTS": "true",
            "JMAP_MCP_LOG": "warn",
        },
    )
    async with (
        stdio_client(parameters) as (read, write),
        ClientSession(read, write, elicitation_callback=elicitation) as session,
    ):
        await session.initialize()
        client = Mcp(session)
        await client.tools()
        yield client


@pytest.fixture
async def alice(server: stalwart.Server) -> AsyncIterator[Mcp]:
    async with connect(server, "alice") as client:
        yield client


def imap_login(server: stalwart.Server, user: str) -> imaplib.IMAP4:
    account = server.users[user]
    connection = imaplib.IMAP4("127.0.0.1", server.imap_port)
    connection.starttls(stalwart.insecure_context())
    connection.login(account.address, account.password)
    return connection


@pytest.fixture
def imap(server: stalwart.Server) -> Iterator[imaplib.IMAP4]:
    connection = imap_login(server, "alice")
    yield connection
    connection.logout()


@pytest.fixture
def bob_imap(server: stalwart.Server) -> Iterator[imaplib.IMAP4]:
    connection = imap_login(server, "bob")
    yield connection
    connection.logout()


def pytest_sessionfinish(session: pytest.Session, exitstatus: int) -> None:
    if (
        exitstatus != 0
        or session.config.option.keyword
        or session.config.args != ["tests/integration"]
    ):
        return
    untested = sorted(LISTED - CALLED)
    if untested:
        session.exitstatus = pytest.ExitCode.TESTS_FAILED
        reporter = session.config.pluginmanager.get_plugin("terminalreporter")
        if reporter is not None:
            reporter.write_line(
                f"tools without an integration test: {', '.join(untested)}", red=True
            )
