from __future__ import annotations

import secrets
from datetime import UTC, datetime, timedelta
from typing import TYPE_CHECKING

import anyio
import pytest
from conftest import ToolError, connect, count, special_use
from mcp.types import ElicitResult, ErrorData

if TYPE_CHECKING:
    import imaplib

    import stalwart
    from conftest import Mcp
    from mcp.client.session import ClientRequestContext, ElicitationFnT
    from mcp.types import ElicitRequestParams

pytestmark = pytest.mark.anyio

PROMPTS: list[str] = []


async def approve(
    context: ClientRequestContext,  # noqa: ARG001
    params: ElicitRequestParams,
) -> ElicitResult | ErrorData:
    PROMPTS.append(params.message)
    return ElicitResult(action="accept", content={"send": True})


async def refuse(
    context: ClientRequestContext,  # noqa: ARG001
    params: ElicitRequestParams,
) -> ElicitResult | ErrorData:
    PROMPTS.append(params.message)
    return ElicitResult(action="accept", content={"send": False})


async def decline(
    context: ClientRequestContext,  # noqa: ARG001
    params: ElicitRequestParams,
) -> ElicitResult | ErrorData:
    PROMPTS.append(params.message)
    return ElicitResult(action="decline")


async def draft(client: Mcp, subject: str) -> str:
    created = await client.call(
        "create_draft",
        {"to": [{"email": "bob@example.org"}], "subject": subject, "body": "Hello Bob.\n"},
    )
    return created["id"]


async def settle(imap: imaplib.IMAP4, mailbox: str, subject: str, expected: int) -> None:
    with anyio.fail_after(30):
        while True:
            if count(imap, mailbox, f'SUBJECT "{subject}"') == expected:
                return
            await anyio.sleep(0.5)


def token() -> str:
    return f"send{secrets.token_hex(4)}"


async def test_send_with_token(alice: Mcp, imap: imaplib.IMAP4, bob_imap: imaplib.IMAP4) -> None:
    subject = token()
    draft_id = await draft(alice, subject)

    pending = await alice.call("send_draft", {"id": draft_id})
    assert pending["status"] == "confirm"
    assert [r["email"] for r in pending["preview"]["to"]] == ["bob@example.org"]
    assert count(bob_imap, "INBOX", f'SUBJECT "{subject}"') == 0

    with pytest.raises(ToolError, match="token"):
        await alice.call("send_draft", {"id": draft_id, "confirmation_token": "forged"})

    sent = await alice.call(
        "send_draft", {"id": draft_id, "confirmation_token": pending["confirmationToken"]}
    )
    assert sent["status"] == "sent"
    await settle(bob_imap, "INBOX", subject, 1)
    await settle(imap, special_use(imap, "\\Sent"), subject, 1)
    assert count(imap, special_use(imap, "\\Drafts"), f'SUBJECT "{subject}"') == 0


async def test_token_is_single_use_and_bound(alice: Mcp, bob_imap: imaplib.IMAP4) -> None:
    first = token()
    second = token()
    first_id = await draft(alice, first)
    second_id = await draft(alice, second)
    issued = (await alice.call("send_draft", {"id": first_id}))["confirmationToken"]

    with pytest.raises(ToolError, match="token"):
        await alice.call("send_draft", {"id": second_id, "confirmation_token": issued})
    with pytest.raises(ToolError, match="token"):
        await alice.call("send_draft", {"id": first_id, "confirmation_token": issued})

    assert count(bob_imap, "INBOX", f'SUBJECT "{first}"') == 0
    await alice.call("delete_emails", {"ids": [first_id, second_id]})


async def test_send_with_elicitation(server: stalwart.Server, bob_imap: imaplib.IMAP4) -> None:
    subject = token()
    async with connect(server, "alice", elicitation=approve) as client:
        draft_id = await draft(client, subject)
        sent = await client.call("send_draft", {"id": draft_id})
    assert sent["status"] == "sent"
    assert any("bob@example.org" in prompt and subject in prompt for prompt in PROMPTS)
    await settle(bob_imap, "INBOX", subject, 1)


@pytest.mark.parametrize("answer", [decline, refuse])
async def test_declined_send(
    server: stalwart.Server,
    imap: imaplib.IMAP4,
    bob_imap: imaplib.IMAP4,
    answer: ElicitationFnT,
) -> None:
    subject = token()
    async with connect(server, "alice", elicitation=answer) as client:
        draft_id = await draft(client, subject)
        outcome = await client.call("send_draft", {"id": draft_id})
        assert outcome["status"] == "declined"
        await settle(imap, special_use(imap, "\\Drafts"), subject, 1)
        assert count(bob_imap, "INBOX", f'SUBJECT "{subject}"') == 0
        await client.call("delete_emails", {"ids": [draft_id]})


async def test_schedule_and_cancel(
    server: stalwart.Server, imap: imaplib.IMAP4, bob_imap: imaplib.IMAP4
) -> None:
    subject = token()
    later = (datetime.now(UTC) + timedelta(days=1)).isoformat(timespec="seconds")
    async with connect(server, "alice", "--skip-send-confirmation") as client:
        draft_id = await draft(client, subject)
        with pytest.raises(ToolError, match="past"):
            await client.call("send_draft", {"id": draft_id, "send_at": "2001-01-01T00:00:00Z"})
        with pytest.raises(ToolError, match="at most"):
            await client.call("send_draft", {"id": draft_id, "send_at": "2999-01-01T00:00:00Z"})

        outcome = await client.call("send_draft", {"id": draft_id, "send_at": later})
        assert outcome["status"] == "scheduled"
        scheduled = (await client.call("list_scheduled", {}))["scheduled"]
        assert [s["id"] for s in scheduled if s["emailId"] == draft_id] == [outcome["submissionId"]]
        assert "bob@example.org" in scheduled[0]["recipients"]

        await client.call("cancel_scheduled", {"id": outcome["submissionId"]})
        assert not (await client.call("list_scheduled", {}))["scheduled"]
        await settle(imap, special_use(imap, "\\Drafts"), subject, 1)
        assert count(bob_imap, "INBOX", f'SUBJECT "{subject}"') == 0
        await client.call("delete_emails", {"ids": [draft_id]})


async def test_skip_confirmation(server: stalwart.Server, bob_imap: imaplib.IMAP4) -> None:
    subject = token()
    async with connect(server, "alice", "--skip-send-confirmation") as client:
        draft_id = await draft(client, subject)
        sent = await client.call("send_draft", {"id": draft_id})
    assert sent["status"] == "sent"
    await settle(bob_imap, "INBOX", subject, 1)
