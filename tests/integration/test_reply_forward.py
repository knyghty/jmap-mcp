from __future__ import annotations

import email
import email.policy
import secrets
from email.message import EmailMessage
from email.utils import make_msgid
from typing import TYPE_CHECKING

import anyio
import pytest
from conftest import ToolError, special_use

if TYPE_CHECKING:
    import imaplib

    from conftest import Mcp

pytestmark = pytest.mark.anyio

CSV = b"region,total\nnorth,10\n"


async def original(alice: Mcp, imap: imaplib.IMAP4, subject: str, message_id: str) -> str:
    built = EmailMessage()
    built["Subject"] = subject
    built["From"] = "Bob <bob@example.org>"
    built["To"] = "alice@example.org"
    built["Cc"] = "dave@example.org"
    built["Message-ID"] = message_id
    built.set_content("First line.\n\nSecond line.\n")
    built.add_attachment(CSV, maintype="text", subtype="csv", filename="totals.csv")
    status, _ = imap.append("INBOX", "", None, built.as_bytes())
    assert status == "OK"
    with anyio.fail_after(30):
        while True:
            found = (await alice.call("search_emails", {"subject": subject}))["emails"]
            if found:
                return found[0]["id"]
            await anyio.sleep(0.5)


async def fetch_draft(imap: imaplib.IMAP4, subject: str) -> EmailMessage:
    drafts = special_use(imap, "\\Drafts")
    with anyio.fail_after(30):
        while True:
            imap.select(f'"{drafts}"', readonly=True)
            _, found = imap.search(None, f'SUBJECT "{subject}"')
            assert isinstance(found[0], bytes)
            numbers = found[0].split()
            if len(numbers) == 1:
                break
            await anyio.sleep(0.5)
    _, fetched = imap.fetch(numbers[0].decode(), "(RFC822)")
    raw = fetched[0]
    assert isinstance(raw, tuple)
    parsed = email.message_from_bytes(raw[1], policy=email.policy.default)
    assert isinstance(parsed, EmailMessage)
    return parsed


def text(message: EmailMessage) -> str:
    body = message.get_body(("plain",))
    assert body is not None
    return body.get_content()


async def test_reply_and_reply_all(alice: Mcp, imap: imaplib.IMAP4) -> None:
    subject = f"Plans {secrets.token_hex(4)}"
    message_id = make_msgid(domain="example.org")
    original_id = await original(alice, imap, subject, message_id)

    reply = await alice.call(
        "create_draft", {"in_reply_to_id": original_id, "body": "Sounds good."}
    )
    draft = await fetch_draft(imap, f"Re: {subject}")
    assert str(draft["To"]) == "Bob <bob@example.org>"
    assert draft["Cc"] is None
    assert draft["In-Reply-To"] == message_id
    assert message_id in str(draft["References"])
    body = text(draft)
    assert body.startswith("Sounds good.")
    assert "> First line." in body
    assert "> Second line." in body
    assert not list(draft.iter_attachments())

    reply_all = await alice.call(
        "create_draft",
        {
            "in_reply_to_id": original_id,
            "reply_all": True,
            "subject": f"All {subject}",
            "body": "Adding everyone.",
        },
    )
    draft = await fetch_draft(imap, f"All {subject}")
    assert "bob@example.org" in str(draft["To"])
    assert str(draft["Cc"]) == "dave@example.org"
    await alice.call("delete_emails", {"ids": [reply["id"], reply_all["id"], original_id]})


async def test_forward(alice: Mcp, imap: imaplib.IMAP4) -> None:
    subject = f"Totals {secrets.token_hex(4)}"
    original_id = await original(alice, imap, subject, make_msgid(domain="example.org"))

    forward = await alice.call(
        "create_draft",
        {"forward_id": original_id, "to": [{"email": "bob@example.org"}], "body": "FYI."},
    )
    draft = await fetch_draft(imap, f"Fwd: {subject}")
    assert str(draft["To"]) == "bob@example.org"
    assert draft["In-Reply-To"] is None
    body = text(draft)
    assert body.startswith("FYI.")
    assert "Forwarded message" in body
    assert "Second line." in body
    files = {part.get_filename(): part.get_content() for part in draft.iter_attachments()}
    assert files["totals.csv"].replace("\r\n", "\n").encode() == CSV
    await alice.call("delete_emails", {"ids": [forward["id"], original_id]})


async def send(alice: Mcp, draft_id: str) -> None:
    pending = await alice.call("send_draft", {"id": draft_id})
    sent = await alice.call(
        "send_draft", {"id": draft_id, "confirmation_token": pending["confirmationToken"]}
    )
    assert sent["status"] == "sent"


def flags(imap: imaplib.IMAP4, subject: str) -> str:
    imap.select("INBOX", readonly=True)
    _, found = imap.search(None, f'SUBJECT "{subject}"')
    assert isinstance(found[0], bytes)
    [number] = found[0].split()
    _, fetched = imap.fetch(number.decode(), "(FLAGS)")
    return str(fetched[0])


async def test_sending_marks_the_original(alice: Mcp, imap: imaplib.IMAP4) -> None:
    subject = f"Marks {secrets.token_hex(4)}"
    replied = await original(alice, imap, f"Asked {subject}", make_msgid(domain="example.org"))
    forwarded = await original(alice, imap, f"Told {subject}", make_msgid(domain="example.org"))
    assert "\\Answered" not in flags(imap, f"Asked {subject}")

    reply = await alice.call("create_draft", {"in_reply_to_id": replied, "body": "Yes."})
    await send(alice, reply["id"])
    forward = await alice.call(
        "create_draft",
        {"forward_id": forwarded, "to": [{"email": "bob@example.org"}], "body": "FYI."},
    )
    await send(alice, forward["id"])

    asked = flags(imap, f"Asked {subject}")
    told = flags(imap, f"Told {subject}")
    assert "\\Answered" in asked
    assert "$Forwarded" not in asked
    assert "$Forwarded" in told
    assert "\\Answered" not in told
    await alice.call("delete_emails", {"ids": [replied, forwarded]})


async def test_reply_forward_rejects_bad_input(alice: Mcp) -> None:
    with pytest.raises(ToolError, match="not both"):
        await alice.call("create_draft", {"in_reply_to_id": "a", "forward_id": "b"})
    with pytest.raises(ToolError, match="reply_all"):
        await alice.call("create_draft", {"reply_all": True, "body": "x"})
