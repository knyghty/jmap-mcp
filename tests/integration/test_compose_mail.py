from __future__ import annotations

import base64
import email
import email.policy
import secrets
from email.message import EmailMessage
from typing import TYPE_CHECKING

import pytest
from conftest import ToolError, count, settle, special_use

if TYPE_CHECKING:
    import imaplib

    import stalwart
    from conftest import Mcp

pytestmark = pytest.mark.anyio

CSV = b"region,total\nnorth,10\n"


async def test_list_identities(alice: Mcp, server: stalwart.Server) -> None:
    identities = (await alice.call("list_identities"))["identities"]
    assert server.users["alice"].address in {identity["email"] for identity in identities}


async def test_draft_with_attachment(alice: Mcp, imap: imaplib.IMAP4) -> None:
    token = f"draft{secrets.token_hex(4)}"
    uploaded = await alice.call(
        "upload_attachment",
        {"content_base64": base64.b64encode(CSV).decode(), "type": "text/csv"},
    )
    assert uploaded["size"] == len(CSV)

    draft = await alice.call(
        "create_draft",
        {
            "to": [{"email": "bob@example.org", "name": "Bob"}],
            "subject": f"Draft {token}",
            "body": "See the totals.\n",
            "attachments": [
                {"blob_id": uploaded["blobId"], "name": "totals.csv", "type": "text/csv"}
            ],
        },
    )
    assert draft["id"]

    drafts = special_use(imap, "\\Drafts")
    await settle(imap, drafts, token, 1)
    assert count(imap, drafts, f'SUBJECT "{token}" DRAFT') == 1
    _, found = imap.search(None, f'SUBJECT "{token}"')
    assert isinstance(found[0], bytes)
    _, fetched = imap.fetch(found[0].split()[0].decode(), "(RFC822)")
    raw = fetched[0]
    assert isinstance(raw, tuple)
    parsed = email.message_from_bytes(raw[1], policy=email.policy.default)
    assert isinstance(parsed, EmailMessage)
    assert "bob@example.org" in str(parsed["To"])
    body = parsed.get_body(("plain",))
    assert body is not None
    assert "See the totals." in body.get_content()
    attachments = {part.get_filename(): part.get_content() for part in parsed.iter_attachments()}
    assert attachments["totals.csv"].replace("\r\n", "\n").encode() == CSV

    await alice.call("delete_emails", {"ids": [draft["id"]]})


async def test_draft_rejects_bad_input(alice: Mcp) -> None:
    with pytest.raises(ToolError, match="body"):
        await alice.call("create_draft", {"subject": "x"})
    with pytest.raises(ToolError, match="base64"):
        await alice.call("upload_attachment", {"content_base64": "!!", "type": "text/plain"})
