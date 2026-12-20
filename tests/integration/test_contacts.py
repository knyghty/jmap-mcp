from __future__ import annotations

import secrets
from typing import TYPE_CHECKING

import anyio
import pytest
from conftest import carddav_objects, dav_collections

if TYPE_CHECKING:
    import stalwart
    from conftest import Mcp

pytestmark = pytest.mark.anyio


async def test_contact_lifecycle(server: stalwart.Server, alice: Mcp) -> None:
    tag = secrets.token_hex(4)
    book = await alice.call("create_address_book", {"name": f"People {tag}"})
    href = dav_collections(server, "alice", "card")[f"People {tag}"]
    listed = (await alice.call("list_address_books", {}))["address_books"]
    assert any(b["id"] == book["id"] for b in listed)

    created = await alice.call(
        "create_contact",
        {
            "address_book_id": book["id"],
            "card": {
                "name": {"full": f"Ada {tag}"},
                "emails": {"e1": {"address": f"ada-{tag}@example.org"}},
            },
        },
    )
    [vcard] = carddav_objects(server, "alice", href)
    assert f"FN:Ada {tag}" in vcard
    assert f"ada-{tag}@example.org" in vcard

    with anyio.fail_after(30):
        while True:
            found = (await alice.call("search_contacts", {"text": tag}))["contacts"]
            if found:
                break
            await anyio.sleep(0.5)
    assert [c["id"] for c in found] == [created["id"]]

    patch = {"name/full": f"Ada King {tag}"}
    await alice.call("update_contact", {"id": created["id"], "patch": patch})
    [vcard] = carddav_objects(server, "alice", href)
    assert f"FN:Ada King {tag}" in vcard
    card = (await alice.call("get_contact", {"id": created["id"]}))["contacts"][0]
    assert card["name"]["full"] == f"Ada King {tag}"

    await alice.call("delete_contact", {"id": created["id"]})
    assert carddav_objects(server, "alice", href) == []

    await alice.call("update_address_book", {"id": book["id"], "name": f"Friends {tag}"})
    assert f"Friends {tag}" in dav_collections(server, "alice", "card")
    await alice.call("delete_address_book", {"id": book["id"]})
    assert f"Friends {tag}" not in dav_collections(server, "alice", "card")
