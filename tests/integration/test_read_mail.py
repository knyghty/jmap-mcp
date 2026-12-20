from __future__ import annotations

import base64
import imaplib
import secrets
import time
from dataclasses import dataclass
from datetime import UTC, datetime
from email.message import EmailMessage
from email.utils import format_datetime, make_msgid
from typing import TYPE_CHECKING, Any

import anyio
import pytest
import stalwart
from conftest import ToolError
from mcp.types import ImageContent, TextContent

if TYPE_CHECKING:
    from conftest import Mcp

pytestmark = pytest.mark.anyio

PNG = base64.b64decode(
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg=="
)
CSV = "region,total\nnorth,10\nsouth,20\n"


@dataclass(frozen=True)
class Seeded:
    token: str
    report_id: str


def append(imap: imaplib.IMAP4, message: EmailMessage, sent: datetime, flags: str = "") -> None:
    when = imaplib.Time2Internaldate(sent.timestamp())
    status, _ = imap.append("INBOX", flags, when, message.as_bytes())
    assert status == "OK"


def wait_for_index(imap: imaplib.IMAP4, token: str, count: int) -> None:
    imap.select("INBOX", readonly=True)
    deadline = time.monotonic() + 30
    while time.monotonic() < deadline:
        status, found = imap.search(None, "TEXT", token)
        assert status == "OK"
        assert isinstance(found[0], bytes)
        if len(found[0].split()) == count:
            return
        time.sleep(0.5)
    msg = f"the server did not index {count} messages"
    raise TimeoutError(msg)


def message(subject: str, sender: str, sent: datetime, **headers: str) -> EmailMessage:
    built = EmailMessage()
    built["Subject"] = subject
    built["From"] = sender
    built["To"] = "alice@example.org"
    built["Date"] = format_datetime(sent)
    for name, value in headers.items():
        built[name.replace("_", "-")] = value
    return built


@pytest.fixture(scope="module")
def seeded(server: stalwart.Server) -> Seeded:
    token = f"tok{secrets.token_hex(4)}"
    account = server.users["alice"]
    imap = imaplib.IMAP4("127.0.0.1", server.imap_port)
    imap.starttls(stalwart.insecure_context())
    imap.login(account.address, account.password)

    report_id = make_msgid(domain="example.net")
    report_sent = datetime(2026, 3, 1, 9, 0, tzinfo=UTC)
    report = message(
        f"Quarterly report {token}",
        "Carol Example <carol@example.net>",
        report_sent,
        Message_ID=report_id,
    )
    report.set_content("The numbers are attached.\n")
    report.add_attachment(CSV.encode(), maintype="text", subtype="csv", filename="totals.csv")
    report.add_attachment(PNG, maintype="image", subtype="png", filename="chart.png")
    append(imap, report, report_sent)

    reply_sent = datetime(2026, 3, 2, 9, 0, tzinfo=UTC)
    reply = message(
        f"Re: Quarterly report {token}",
        "Bob <bob@example.org>",
        reply_sent,
        In_Reply_To=report_id,
        References=report_id,
    )
    reply.set_content("Thanks, looks good.\n")
    append(imap, reply, reply_sent, r"(\Seen)")

    newsletter_sent = datetime(2026, 4, 1, 9, 0, tzinfo=UTC)
    newsletter = message(f"Newsletter {token}", "News <news@example.com>", newsletter_sent)
    newsletter.set_content(
        "<html><body><h1>Big news</h1><p>Read <a href='https://example.com/more'>more</a>.</p></body></html>",
        subtype="html",
    )
    append(imap, newsletter, newsletter_sent, r"(\Flagged)")
    wait_for_index(imap, token, 3)
    imap.logout()
    return Seeded(token=token, report_id=report_id)


async def search(alice: Mcp, seeded: Seeded, **arguments: Any) -> list[dict[str, Any]]:  # noqa: ANN401
    result = await alice.call("search_emails", {"text": seeded.token, **arguments})
    return result["emails"]


def subjects(emails: list[dict[str, Any]]) -> list[str]:
    return [e["subject"].replace(f" {e['subject'].split()[-1]}", "") for e in emails]


async def test_search_by_text_newest_first(alice: Mcp, seeded: Seeded) -> None:
    result = await alice.call("search_emails", {"text": seeded.token})
    assert result["total"] == 3  # noqa: PLR2004
    assert subjects(result["emails"]) == ["Newsletter", "Re: Quarterly report", "Quarterly report"]


async def test_search_filters(alice: Mcp, seeded: Seeded) -> None:
    with pytest.raises(ToolError, match="unknown field"):
        await search(alice, seeded, from_="carol")
    assert subjects(await search(alice, seeded, **{"from": "carol"})) == ["Quarterly report"]
    assert subjects(await search(alice, seeded, flagged=True)) == ["Newsletter"]
    assert "Re: Quarterly report" not in subjects(await search(alice, seeded, unread=True))
    assert subjects(await search(alice, seeded, has_attachment=True)) == ["Quarterly report"]
    march = await search(alice, seeded, after="2026-03-01T12:00:00Z", before="2026-03-31T00:00:00Z")
    assert subjects(march) == ["Re: Quarterly report"]
    assert len(await search(alice, seeded, mailbox_role="inbox")) == 3  # noqa: PLR2004
    assert len(await search(alice, seeded, collapse_threads=True)) == 2  # noqa: PLR2004
    oldest = await search(alice, seeded, ascending=True, limit=1)
    assert subjects(oldest) == ["Quarterly report"]


async def test_get_email_text_and_attachments(alice: Mcp, seeded: Seeded) -> None:
    report = (await search(alice, seeded, has_attachment=True))[0]
    email = await alice.call("get_email", {"id": report["id"]})
    assert "The numbers are attached." in email["body"]
    assert email["from"] == [{"email": "carol@example.net", "name": "Carol Example"}]
    assert email["messageId"] == [seeded.report_id.strip("<>")]
    names = {a["name"]: a for a in email["attachments"]}
    assert set(names) == {"totals.csv", "chart.png"}

    csv = await alice.call_raw(
        "get_attachment", {"blob_id": names["totals.csv"]["blobId"], "type": "text/csv"}
    )
    first = csv.content[0]
    assert isinstance(first, TextContent)
    assert first.text.replace("\r\n", "\n") == CSV

    png = await alice.call_raw(
        "get_attachment", {"blob_id": names["chart.png"]["blobId"], "type": "image/png"}
    )
    image = png.content[0]
    assert isinstance(image, ImageContent)
    assert base64.b64decode(image.data) == PNG


async def test_get_attachment_refuses_a_big_file(alice: Mcp, imap: imaplib.IMAP4) -> None:
    subject = f"Big {secrets.token_hex(4)}"
    built = EmailMessage()
    built["Subject"] = subject
    built["From"] = "carol@example.net"
    built["To"] = "alice@example.org"
    built.set_content("Too big to read.\n")
    built.add_attachment(
        secrets.token_bytes(11 * 1024 * 1024),
        maintype="application",
        subtype="octet-stream",
        filename="big.bin",
    )
    status, _ = imap.append("INBOX", "", None, built.as_bytes())
    assert status == "OK"
    with anyio.fail_after(30):
        while True:
            found = (await alice.call("search_emails", {"subject": subject}))["emails"]
            if found:
                break
            await anyio.sleep(0.5)
    email = await alice.call("get_email", {"id": found[0]["id"]})
    with pytest.raises(ToolError, match="limit"):
        await alice.call("get_attachment", {"blob_id": email["attachments"][0]["blobId"]})
    await alice.call("delete_emails", {"ids": [found[0]["id"]]})


async def test_get_email_html(alice: Mcp, seeded: Seeded) -> None:
    newsletter = (await search(alice, seeded, flagged=True))[0]
    as_text = await alice.call("get_email", {"id": newsletter["id"]})
    assert "Big news" in as_text["body"]
    assert "<h1>" not in as_text["body"]
    as_html = await alice.call("get_email", {"id": newsletter["id"], "body": "html"})
    assert "<h1>Big news</h1>" in as_html["body"]
    bare = await alice.call("get_email", {"id": newsletter["id"], "body": "none"})
    assert bare["body"] is None


async def test_get_thread(alice: Mcp, seeded: Seeded) -> None:
    report = (await search(alice, seeded, has_attachment=True))[0]
    thread = await alice.call("get_thread", {"id": report["threadId"]})
    assert subjects(thread["emails"]) == ["Quarterly report", "Re: Quarterly report"]


async def test_snippets_mark_matches(alice: Mcp, seeded: Seeded) -> None:
    emails = await alice.call("search_emails", {"subject": "Newsletter", "text": seeded.token})
    assert emails["emails"][0]["snippet"] is not None
