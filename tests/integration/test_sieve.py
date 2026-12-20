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


async def test_sieve_filters_mail(server: stalwart.Server, alice: Mcp, imap: imaplib.IMAP4) -> None:
    tag = secrets.token_hex(4)
    folder = f"Filtered {tag}"
    await alice.call("create_mailbox", {"name": folder})

    with pytest.raises(ToolError):
        await alice.call("save_sieve_script", {"name": f"bad {tag}", "content": "if {"})

    script = (
        f'require ["fileinto"];\nif header :contains "subject" "{tag}" {{ fileinto "{folder}"; }}\n'
    )
    saved = await alice.call(
        "save_sieve_script", {"name": f"filter {tag}", "content": script, "activate": True}
    )
    listed = (await alice.call("list_sieve_scripts", {}))["scripts"]
    mine = next(s for s in listed if s["id"] == saved["id"])
    assert mine["active"]
    assert mine["content"] == script

    try:
        async with connect(server, "bob", "--skip-send-confirmation") as bob:
            created = await bob.call(
                "create_draft",
                {"to": [{"email": "alice@example.org"}], "subject": f"Report {tag}", "body": "Hi"},
            )
            await bob.call("send_draft", {"id": created["id"]})
        await settle(imap, folder, f"Report {tag}", 1)
    finally:
        await alice.call("activate_sieve_script", {})
        await alice.call("delete_sieve_script", {"id": saved["id"]})
    listed = (await alice.call("list_sieve_scripts", {}))["scripts"]
    assert all(s["id"] != saved["id"] for s in listed)
