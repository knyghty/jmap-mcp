"""Run the main tools against Cyrus and check each effect with IMAP, CalDAV or CardDAV."""

from __future__ import annotations

import re
import secrets
from email.message import EmailMessage
from typing import TYPE_CHECKING

import anyio
import pytest
from conftest import USER, dav

if TYPE_CHECKING:
    import imaplib

    from conftest import Mcp

pytestmark = pytest.mark.anyio

CALENDAR = f"/dav/calendars/user/{USER}/Default/"
ADDRESS_BOOK = f"/dav/addressbooks/user/{USER}/Default/"


def count(imap: imaplib.IMAP4, mailbox: str, criteria: str) -> int:
    assert imap.select(mailbox, readonly=True)[0] == "OK"
    _, found = imap.search(None, criteria)
    assert isinstance(found[0], bytes)
    return len(found[0].split())


async def settle(imap: imaplib.IMAP4, mailbox: str, criteria: str, expected: int) -> None:
    with anyio.fail_after(30):
        while True:
            if count(imap, mailbox, criteria) == expected:
                return
            await anyio.sleep(0.5)


def report(path: str, query: str, data: str) -> str:
    namespace = "caldav" if query == "calendar" else "carddav"
    filters = ""
    if query == "calendar":
        filters = '<c:filter><c:comp-filter name="VCALENDAR"/></c:filter>'
    return dav(
        "REPORT",
        path,
        f'<?xml version="1.0"?><c:{query}-query xmlns:d="DAV:" '
        f'xmlns:c="urn:ietf:params:xml:ns:{namespace}"><d:prop><c:{data}/></d:prop>'
        f"{filters}</c:{query}-query>",
    ).replace("\r\n ", "")


async def test_mail(user1: Mcp, imap: imaplib.IMAP4) -> None:
    subject = f"Cyrus {secrets.token_hex(4)}"
    built = EmailMessage()
    built["Subject"] = subject
    built["From"] = "carol@example.net"
    built["To"] = "user1@example.com"
    built.set_content("Hello from IMAP.\n")
    assert imap.append("INBOX", "", None, built.as_bytes())[0] == "OK"
    with anyio.fail_after(30):
        while True:
            found = (await user1.call("search_emails", {"subject": subject}))["emails"]
            if found:
                break
            await anyio.sleep(0.5)
    email = await user1.call("get_email", {"id": found[0]["id"]})
    assert "Hello from IMAP." in email["body"]

    await user1.call("update_emails", {"ids": [email["id"]], "add_keywords": ["$flagged"]})
    assert count(imap, "INBOX", f'SUBJECT "{subject}" FLAGGED') == 1
    await user1.call("move_emails", {"ids": [email["id"]], "mailbox_role": "trash"})
    assert count(imap, "INBOX", f'SUBJECT "{subject}"') == 0
    assert count(imap, "Trash", f'SUBJECT "{subject}"') == 1

    draft = await user1.call(
        "create_draft",
        {"to": [{"email": "carol@example.net"}], "subject": f"Re: {subject}", "body": "Hi."},
    )
    await settle(imap, "Drafts", f'SUBJECT "Re: {subject}" DRAFT', 1)
    await user1.call("delete_emails", {"ids": [email["id"], draft["id"]]})
    await settle(imap, "Drafts", f'SUBJECT "Re: {subject}"', 0)


async def test_events(user1: Mcp) -> None:
    title = f"Standup {secrets.token_hex(4)}"
    created = await user1.call(
        "create_event",
        {
            "event": {
                "title": title,
                "start": "2027-02-01T09:00:00",
                "timeZone": "Europe/Amsterdam",
                "duration": "PT15M",
                "recurrenceRules": [
                    {"@type": "RecurrenceRule", "frequency": "weekly", "count": 3}
                ],
            }
        },
    )
    ics = report(CALENDAR, "calendar", "calendar-data")
    event = next(block for block in ics.split("BEGIN:VEVENT") if f"SUMMARY:{title}" in block)
    assert "RRULE:FREQ=WEEKLY;COUNT=3" in event

    found = await user1.call(
        "search_events",
        {"after": "2027-02-07T00:00:00Z", "before": "2027-02-10T00:00:00Z", "expand": True},
    )
    assert [e for e in found["events"] if e.get("title") == title]

    await user1.call("delete_event", {"id": created["id"]})
    assert f"SUMMARY:{title}" not in report(CALENDAR, "calendar", "calendar-data")


async def test_contacts(user1: Mcp) -> None:
    name = f"Ada {secrets.token_hex(4)}"
    created = await user1.call(
        "create_contact",
        {"card": {"name": {"full": name}, "emails": {"e1": {"address": "ada@example.net"}}}},
    )
    cards = report(ADDRESS_BOOK, "addressbook", "address-data")
    assert re.search(rf"FN[^:]*:{name}", cards)
    found = await user1.call("search_contacts", {"text": name})
    assert [c["id"] for c in found["contacts"]] == [created["id"]]

    await user1.call("delete_contact", {"id": created["id"]})
    assert name not in report(ADDRESS_BOOK, "addressbook", "address-data")
