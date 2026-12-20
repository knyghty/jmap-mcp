from __future__ import annotations

import secrets
from typing import TYPE_CHECKING

import pytest
from conftest import ToolError, caldav_objects, dav_collections

if TYPE_CHECKING:
    import stalwart
    from conftest import Mcp

pytestmark = pytest.mark.anyio

WEEKLY = {"@type": "RecurrenceRule", "frequency": "weekly", "count": 3}


async def test_repeating_event(server: stalwart.Server, alice: Mcp) -> None:
    tag = secrets.token_hex(4)
    calendar = await alice.call("create_calendar", {"name": f"Events {tag}"})
    href = dav_collections(server, "alice", "cal")[f"Events {tag}"]
    event = {
        "title": f"Standup {tag}",
        "start": "2027-02-01T09:00:00",
        "timeZone": "Europe/Amsterdam",
        "duration": "PT15M",
    }

    with pytest.raises(ToolError, match="offset"):
        await alice.call(
            "create_event",
            {"calendar_id": calendar["id"], "event": event | {"start": "2027-02-01T08:00:00Z"}},
        )
    with pytest.raises(ToolError, match="one recurrence rule"):
        await alice.call(
            "create_event",
            {"calendar_id": calendar["id"], "event": event | {"recurrenceRules": [WEEKLY] * 2}},
        )

    created = await alice.call(
        "create_event",
        {"calendar_id": calendar["id"], "event": event | {"recurrenceRules": [WEEKLY]}},
    )
    [ics] = caldav_objects(server, "alice", href)
    assert "RRULE:FREQ=WEEKLY;COUNT=3" in ics
    assert f"SUMMARY:Standup {tag}" in ics

    found = await alice.call(
        "search_events",
        {
            "calendar_id": calendar["id"],
            "after": "2027-01-31T00:00:00Z",
            "before": "2027-03-01T00:00:00Z",
            "expand": True,
        },
    )
    assert len(found["events"]) == WEEKLY["count"]

    await alice.call(
        "update_event",
        {
            "id": created["id"],
            "recurrence_id": "2027-02-08T09:00:00",
            "patch": {"title": f"Moved {tag}"},
        },
    )
    await alice.call("delete_event", {"id": created["id"], "recurrence_id": "2027-02-15T09:00:00"})
    [ics] = caldav_objects(server, "alice", href)
    assert "RECURRENCE-ID" in ics
    assert f"SUMMARY:Moved {tag}" in ics
    assert "EXDATE" in ics
    assert (await alice.call("get_event", {"id": created["id"]}))["events"][0]["title"] == (
        f"Standup {tag}"
    )

    await alice.call("delete_event", {"id": created["id"]})
    assert caldav_objects(server, "alice", href) == []
    await alice.call("delete_calendar", {"id": calendar["id"]})
