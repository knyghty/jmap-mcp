from __future__ import annotations

import re
import secrets
from email.message import EmailMessage
from typing import TYPE_CHECKING

import anyio
import pytest
from conftest import ToolError

if TYPE_CHECKING:
    import imaplib

    from conftest import Mcp

pytestmark = pytest.mark.anyio


def count(imap: imaplib.IMAP4, mailbox: str, criteria: str) -> int:
    status, _ = imap.select(f'"{mailbox}"', readonly=True)
    assert status == "OK", mailbox
    status, found = imap.search(None, criteria)
    assert status == "OK"
    assert isinstance(found[0], bytes)
    return len(found[0].split())


def trash_name(imap: imaplib.IMAP4) -> str:
    _, listed = imap.list()
    for line in listed:
        assert isinstance(line, bytes)
        decoded = line.decode()
        if "\\Trash" in decoded:
            match = re.search(r'"([^"]+)"$|(\S+)$', decoded)
            assert match is not None
            return match.group(1) or match.group(2)
    msg = "no trash mailbox"
    raise AssertionError(msg)


async def seed(alice: Mcp, imap: imaplib.IMAP4, token: str, total: int) -> list[str]:
    for number in range(total):
        built = EmailMessage()
        built["Subject"] = f"Organise {token} {number}"
        built["From"] = "carol@example.net"
        built["To"] = "alice@example.org"
        built.set_content("Body.\n")
        status, _ = imap.append("INBOX", "", None, built.as_bytes())
        assert status == "OK"
    with anyio.fail_after(30):
        while True:
            found = await alice.call("search_emails", {"subject": token})
            if len(found["emails"]) == total:
                return [email["id"] for email in found["emails"]]
            await anyio.sleep(0.5)


async def test_organize_lifecycle(alice: Mcp, imap: imaplib.IMAP4) -> None:
    token = f"org{secrets.token_hex(4)}"
    subject = f'SUBJECT "{token}"'
    folder = f"Organise-{token}"
    ids = await seed(alice, imap, token, 2)

    result = await alice.call(
        "update_emails", {"ids": ids, "add_keywords": ["$flagged", "$seen", "projx"]}
    )
    assert sorted(result["changed"]) == sorted(ids)
    assert count(imap, "INBOX", f"{subject} FLAGGED SEEN KEYWORD projx") == 2  # noqa: PLR2004

    await alice.call("update_emails", {"ids": ids, "remove_keywords": ["$flagged"]})
    assert count(imap, "INBOX", f"{subject} UNFLAGGED KEYWORD projx") == 2  # noqa: PLR2004

    assert imap.create(f'"{folder}"')[0] == "OK"
    mailboxes = (await alice.call("list_mailboxes"))["mailboxes"]
    folder_id = next(m["id"] for m in mailboxes if m["name"] == folder)
    await alice.call("update_emails", {"ids": ids[:1], "add_mailbox_ids": [folder_id]})
    assert count(imap, folder, subject) == 1
    assert count(imap, "INBOX", subject) == 2  # noqa: PLR2004

    await alice.call("move_emails", {"ids": ids, "mailbox_id": folder_id})
    assert count(imap, "INBOX", subject) == 0
    assert count(imap, folder, subject) == 2  # noqa: PLR2004

    await alice.call("move_emails", {"ids": ids, "mailbox_role": "trash"})
    trash = trash_name(imap)
    assert count(imap, folder, subject) == 0
    assert count(imap, trash, subject) == 2  # noqa: PLR2004

    result = await alice.call("delete_emails", {"ids": [*ids, "missing"]})
    assert sorted(result["changed"]) == sorted(ids)
    assert list(result["failed"]) == ["missing"]
    assert count(imap, trash, subject) == 0

    imap.select("INBOX")
    assert imap.delete(f'"{folder}"')[0] == "OK"


async def test_organize_rejects_empty_requests(alice: Mcp) -> None:
    with pytest.raises(ToolError, match="at least one change"):
        await alice.call("update_emails", {"ids": ["x"]})
    with pytest.raises(ToolError, match="at least one message"):
        await alice.call("delete_emails", {"ids": []})
    with pytest.raises(ToolError, match="mailbox_id or mailbox_role"):
        await alice.call("move_emails", {"ids": ["x"]})
