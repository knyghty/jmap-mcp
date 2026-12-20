from __future__ import annotations

import uuid
from typing import TYPE_CHECKING

import pytest
from conftest import dav, dav_collections

if TYPE_CHECKING:
    import stalwart
    from conftest import Mcp

pytestmark = pytest.mark.anyio


async def test_busy_period(server: stalwart.Server, alice: Mcp) -> None:
    uid = str(uuid.uuid4())
    calendar = next(iter(dav_collections(server, "alice", "cal").values()))
    ics = (
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//jmap-mcp tests//EN\r\n"
        f"BEGIN:VEVENT\r\nUID:{uid}\r\nDTSTAMP:20270101T000000Z\r\n"
        "DTSTART:20270301T100000Z\r\nDTEND:20270301T110000Z\r\nSUMMARY:Busy\r\n"
        "END:VEVENT\r\nEND:VCALENDAR\r\n"
    )
    dav(server, "alice", "PUT", f"{calendar}{uid}.ics", ics)

    result = await alice.call(
        "get_availability",
        {"start": "2027-03-01T00:00:00Z", "end": "2027-03-02T00:00:00Z"},
    )
    assert [(p["utcStart"], p["utcEnd"]) for p in result["busy"]] == [
        ("2027-03-01T10:00:00Z", "2027-03-01T11:00:00Z")
    ]
    dav(server, "alice", "DELETE", f"{calendar}{uid}.ics")
