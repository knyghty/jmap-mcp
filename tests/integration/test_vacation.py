from __future__ import annotations

import secrets
from typing import TYPE_CHECKING

import pytest
from conftest import ToolError, connect, settle

if TYPE_CHECKING:
    import imaplib

    import stalwart
    from conftest import Mcp

pytestmark = pytest.mark.anyio


async def test_vacation_reply(server: stalwart.Server, alice: Mcp, bob_imap: imaplib.IMAP4) -> None:
    away = f"Away {secrets.token_hex(4)}"
    with pytest.raises(ToolError, match="body"):
        await alice.call("set_vacation", {"enabled": True})

    state = await alice.call(
        "set_vacation",
        {
            "enabled": True,
            "subject": away,
            "body": "Back next week.",
            "to_date": "2999-01-01T00:00:00Z",
        },
    )
    assert state["enabled"]
    assert state["subject"] == away
    assert (await alice.call("get_vacation", {}))["body"] == "Back next week."

    try:
        async with connect(server, "bob", "--skip-send-confirmation") as bob:
            created = await bob.call(
                "create_draft",
                {"to": [{"email": "alice@example.org"}], "subject": "Lunch?", "body": "Free?\n"},
            )
            await bob.call("send_draft", {"id": created["id"]})
        await settle(bob_imap, "INBOX", away, 1)
    finally:
        assert not (await alice.call("set_vacation", {"enabled": False}))["enabled"]
