from __future__ import annotations

import secrets
from typing import TYPE_CHECKING

import pytest
from conftest import ToolError, dav_collections

if TYPE_CHECKING:
    import stalwart
    from conftest import Mcp

pytestmark = pytest.mark.anyio


async def test_calendar_lifecycle(server: stalwart.Server, alice: Mcp) -> None:
    name = f"Work {secrets.token_hex(4)}"
    created = await alice.call("create_calendar", {"name": name, "color": "#3a87ad"})
    assert name in dav_collections(server, "alice", "cal")
    listed = (await alice.call("list_calendars", {}))["calendars"]
    assert any(c["id"] == created["id"] and c["color"] == "#3a87ad" for c in listed)

    renamed = f"{name} renamed"
    await alice.call("update_calendar", {"id": created["id"], "name": renamed})
    names = dav_collections(server, "alice", "cal")
    assert renamed in names
    assert name not in names

    await alice.call("delete_calendar", {"id": created["id"]})
    assert renamed not in dav_collections(server, "alice", "cal")
    with pytest.raises(ToolError, match="refused"):
        await alice.call("delete_calendar", {"id": created["id"]})
