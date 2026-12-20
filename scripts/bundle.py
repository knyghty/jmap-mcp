"""Build the Claude Desktop extension (an MCP bundle) from release binaries."""

from __future__ import annotations

import argparse
import json
import tomllib
import zipfile
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parent.parent
EXECUTABLE = 0o100755 << 16


def manifest(version: str, description: str) -> dict[str, Any]:
    text = {"type": "string", "required": False, "default": ""}
    secret = {**text, "sensitive": True}
    return {
        "manifest_version": "0.3",
        "name": "jmap-mcp",
        "display_name": "JMAP mail, calendars and contacts",
        "version": version,
        "description": description,
        "author": {"name": "jmap-mcp contributors"},
        "repository": {"type": "git", "url": "https://github.com/knyghty/jmap-mcp"},
        "license": "Apache-2.0 OR MIT",
        "server": {
            "type": "binary",
            "entry_point": "server/jmap-mcp",
            "mcp_config": {
                "command": "${__dirname}/server/jmap-mcp",
                "args": [],
                "env": {
                    "JMAP_MCP_URL": "${user_config.url}",
                    "JMAP_MCP_USERNAME": "${user_config.username}",
                    "JMAP_MCP_PASSWORD": "${user_config.password}",
                    "JMAP_MCP_TOKEN": "${user_config.token}",
                    "JMAP_MCP_READ_ONLY": "${user_config.read_only}",
                },
            },
        },
        "user_config": {
            "url": {
                "type": "string",
                "title": "JMAP server",
                "description": "Server address, such as https://jmap.example.com",
                "required": True,
            },
            "username": {
                **text,
                "title": "User name",
                "description": "Your login, with a password. Leave it empty to use an API token.",
            },
            "password": {
                **secret,
                "title": "Password",
                "description": "Password or app password for the user name.",
            },
            "token": {
                **secret,
                "title": "API token",
                "description": "API token, instead of a user name and password.",
            },
            "read_only": {
                "type": "boolean",
                "title": "Read only",
                "description": "Hide every tool that changes data.",
                "default": False,
            },
        },
        "tools_generated": True,
        "compatibility": {"platforms": ["darwin", "win32"]},
    }


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--macos", type=Path, required=True, help="universal macOS binary")
    parser.add_argument("--windows", type=Path, required=True, help="Windows binary")
    parser.add_argument("--out", type=Path, required=True, help="bundle to write")
    parser.add_argument("--tag", help="release tag, which must match the crate version")
    args = parser.parse_args()
    package = tomllib.loads((ROOT / "Cargo.toml").read_text())["package"]
    if args.tag and args.tag != f"v{package['version']}":
        parser.error(f"tag {args.tag} does not match version {package['version']}")
    document = manifest(package["version"], package["description"])
    with zipfile.ZipFile(args.out, "w", zipfile.ZIP_DEFLATED) as bundle:
        bundle.writestr("manifest.json", json.dumps(document, indent=2) + "\n")
        for name, source in [("jmap-mcp", args.macos), ("jmap-mcp.exe", args.windows)]:
            entry = zipfile.ZipInfo(f"server/{name}")
            entry.external_attr = EXECUTABLE
            entry.compress_type = zipfile.ZIP_DEFLATED
            bundle.writestr(entry, source.read_bytes())
        for license_file in sorted(ROOT.glob("LICENSE-*")):
            bundle.write(license_file, license_file.name)


if __name__ == "__main__":
    main()
