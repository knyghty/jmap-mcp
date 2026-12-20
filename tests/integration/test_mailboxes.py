from __future__ import annotations

import secrets
from typing import TYPE_CHECKING, Any

import pytest
from conftest import ToolError, connect

if TYPE_CHECKING:
    import imaplib

    import stalwart
    from conftest import Mcp

pytestmark = pytest.mark.anyio


def imap_folders(imap: imaplib.IMAP4) -> set[str]:
    status, lines = imap.list()
    assert status == "OK"
    names: set[str] = set()
    for line in lines:
        assert isinstance(line, bytes)
        names.add(line.decode().rsplit(' "/" ', 1)[1].strip('"'))
    return names


def by_path(mailboxes: list[dict[str, Any]], path: str) -> dict[str, Any]:
    return next(m for m in mailboxes if m["path"] == path)


async def test_list_accounts(alice: Mcp, server: stalwart.Server) -> None:
    accounts = (await alice.call("list_accounts"))["accounts"]
    assert [a["name"] for a in accounts] == [server.users["alice"].address]
    assert "urn:ietf:params:jmap:mail" in accounts[0]["primaryFor"]


async def test_list_mailboxes_matches_imap(alice: Mcp, imap: imaplib.IMAP4) -> None:
    mailboxes = (await alice.call("list_mailboxes"))["mailboxes"]
    roles = {m["role"] for m in mailboxes}
    assert {"inbox", "drafts", "sent", "trash", "junk"} <= roles
    names = {m["path"] for m in mailboxes if m["role"] != "inbox"}
    assert names <= imap_folders(imap)


async def test_mailbox_lifecycle(alice: Mcp, imap: imaplib.IMAP4) -> None:
    parent_name = f"Parent-{secrets.token_hex(3)}"
    parent = (await alice.call("create_mailbox", {"name": parent_name}))["id"]
    child = (await alice.call("create_mailbox", {"name": "Child", "parent_id": parent}))["id"]
    assert f"{parent_name}/Child" in imap_folders(imap)

    await alice.call("update_mailbox", {"id": child, "name": "Renamed"})
    assert f"{parent_name}/Renamed" in imap_folders(imap)

    await alice.call("update_mailbox", {"id": child, "move_to_top_level": True})
    assert "Renamed" in imap_folders(imap)

    mailboxes = (await alice.call("list_mailboxes"))["mailboxes"]
    assert by_path(mailboxes, "Renamed")["parentId"] is None

    await alice.call("delete_mailbox", {"id": child})
    await alice.call("delete_mailbox", {"id": parent})
    folders = imap_folders(imap)
    assert "Renamed" not in folders
    assert parent_name not in folders


async def test_conflicting_parent_arguments(alice: Mcp) -> None:
    with pytest.raises(ToolError, match="not both"):
        await alice.call("update_mailbox", {"id": "x", "parent_id": "y", "move_to_top_level": True})


async def test_read_only_hides_writes(server: stalwart.Server) -> None:
    async with connect(server, "alice", "--read-only") as client:
        listed = await client.tools()
        assert {"list_accounts", "list_mailboxes", "search_emails"} <= listed
        assert not listed & {"create_mailbox", "update_mailbox", "delete_mailbox"}


async def test_allowlist(server: stalwart.Server) -> None:
    async with connect(server, "alice", "--tools", "list_*,delete_mailbox") as client:
        assert await client.tools() == {
            "list_accounts",
            "list_address_books",
            "list_calendars",
            "list_identities",
            "list_mailboxes",
            "list_scheduled",
            "list_sieve_scripts",
            "delete_mailbox",
        }
