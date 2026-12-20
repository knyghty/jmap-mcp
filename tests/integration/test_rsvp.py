from __future__ import annotations

import secrets
import uuid
from typing import TYPE_CHECKING

import anyio
import pytest
from conftest import caldav_objects, count, dav, dav_collections

if TYPE_CHECKING:
    import imaplib

    import stalwart
    from conftest import Mcp

pytestmark = pytest.mark.anyio


async def test_accept_invitation(
    server: stalwart.Server, alice: Mcp, bob_imap: imaplib.IMAP4
) -> None:
    tag = secrets.token_hex(4)
    uid = str(uuid.uuid4())
    calendar = await alice.call("create_calendar", {"name": f"Invites {tag}"})
    href = dav_collections(server, "alice", "cal")[f"Invites {tag}"]
    ics = (
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//jmap-mcp tests//EN\r\nMETHOD:REQUEST\r\n"
        f"BEGIN:VEVENT\r\nUID:{uid}\r\nDTSTAMP:20270101T000000Z\r\nSEQUENCE:0\r\n"
        f"DTSTART:20270401T100000Z\r\nDTEND:20270401T110000Z\r\nSUMMARY:Review {tag}\r\n"
        "ORGANIZER:mailto:bob@example.org\r\n"
        "ATTENDEE;PARTSTAT=ACCEPTED:mailto:bob@example.org\r\n"
        "ATTENDEE;PARTSTAT=NEEDS-ACTION;RSVP=TRUE:mailto:alice@example.org\r\n"
        "END:VEVENT\r\nEND:VCALENDAR\r\n"
    )
    dav(server, "alice", "PUT", f"{href}{uid}.ics", ics)
    found = await alice.call(
        "search_events",
        {
            "calendar_id": calendar["id"],
            "after": "2027-04-01T00:00:00Z",
            "before": "2027-04-02T00:00:00Z",
        },
    )
    [event] = found["events"]

    pending = await alice.call("rsvp_event", {"id": event["id"], "answer": "accepted"})
    assert pending["status"] == "confirm"
    assert pending["organizer"] == "bob@example.org"
    assert "PARTSTAT=NEEDS-ACTION" in caldav_objects(server, "alice", href)[0]

    sent = await alice.call(
        "rsvp_event",
        {
            "id": event["id"],
            "answer": "accepted",
            "confirmation_token": pending["confirmationToken"],
        },
    )
    assert sent["status"] == "sent"
    [stored] = caldav_objects(server, "alice", href)
    [attendee] = [line for line in stored.split("\r\n") if "mailto:alice@example.org" in line]
    assert "PARTSTAT=ACCEPTED" in attendee
    with anyio.fail_after(30):
        while True:
            if count(bob_imap, "INBOX", f'TEXT "{uid}"') == 1:
                break
            await anyio.sleep(0.5)

    await alice.call("delete_calendar", {"id": calendar["id"], "remove_events": True})
