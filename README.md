# jmap-mcp

jmap-mcp is a [Model Context Protocol](https://modelcontextprotocol.io) (MCP) server for mail, calendars and contacts. It works with any server that implements [JMAP](https://jmap.io), such as Stalwart, Fastmail, Cyrus and Apache James.

The server reads the JMAP session of each account. It offers only the tools that the account supports, so a server without calendars shows no calendar tools.

## Install

For Claude Desktop on macOS or Windows, download `jmap-mcp.mcpb` from the [latest release](https://github.com/knyghty/jmap-mcp/releases/latest) and open it. Claude Desktop asks for the server address and your login: a user name and password, or an API token. It keeps the secrets in the system keychain.

Each release also has static binaries for Linux, macOS and Windows. To install from source, use Cargo:

```sh
cargo install --git https://github.com/knyghty/jmap-mcp
```

## Configure

Give the server one JMAP account with flags or environment variables. If your server issues API tokens, use a bearer token:

```sh
jmap-mcp --url https://jmap.example.com --token-file ~/.config/jmap-mcp/token
```

Use a user name and an app password for HTTP Basic authentication:

```sh
jmap-mcp --url https://jmap.example.com --username me@example.com --password-command "pass show mail"
```

The URL is the server origin or its session URL. The server finds the session at `/.well-known/jmap`.

| Flag | Environment variable | Meaning |
| --- | --- | --- |
| `--url` | `JMAP_MCP_URL` | Server origin or session URL. |
| `--token` | `JMAP_MCP_TOKEN` | Bearer token. |
| `--token-file` | `JMAP_MCP_TOKEN_FILE` | File that holds the bearer token. |
| `--token-command` | `JMAP_MCP_TOKEN_COMMAND` | Command that prints the bearer token. |
| `--username` | `JMAP_MCP_USERNAME` | User name for Basic authentication. |
| `--password` | `JMAP_MCP_PASSWORD` | Password for Basic authentication. |
| `--password-file` | `JMAP_MCP_PASSWORD_FILE` | File that holds the password. |
| `--password-command` | `JMAP_MCP_PASSWORD_COMMAND` | Command that prints the password. |
| `--read-only` | `JMAP_MCP_READ_ONLY` | Hide every tool that changes data. |
| `--skip-send-confirmation` | `JMAP_MCP_SKIP_SEND_CONFIRMATION` | Send without asking you to approve each message. |
| `--tools` | `JMAP_MCP_TOOLS` | Comma-separated tools to expose. A trailing `*` matches a prefix. |
| `--config` | `JMAP_MCP_CONFIG` | Configuration file. |
| `--danger-accept-invalid-certs` | `JMAP_MCP_DANGER_ACCEPT_INVALID_CERTS` | Accept any TLS certificate. Use it only for a test server. |

Set `JMAP_MCP_LOG` to `debug`, `info`, `warn` or `error` to change the log level. Logs go to standard error.

### Configuration file

A configuration file can define more than one account. When `$XDG_CONFIG_HOME/jmap-mcp/config.toml` or `~/.config/jmap-mcp/config.toml` exists, the server reads it. Use `--config` to give another path.

```toml
read_only = false
skip_send_confirmation = false
tools = ["list_*", "create_mailbox"]

[[connections]]
name = "work"
url = "https://jmap.example.com"
token_file = "/run/secrets/work-token"

[[connections]]
name = "home"
url = "https://mail.example.org"
username = "me@example.org"
password_command = "pass show mail"
```

Each connection takes one token source or a username with one password source. Flags add one more connection, named `default` unless you pass `--name`.

### Accounts

One login can reach more than one JMAP account, for example a shared mailbox. Call `list_accounts` to see them. Every tool takes an optional `account` argument. If you leave it out, the tool uses the primary account for its capability.

## Connect

### Claude Code

```sh
claude mcp add jmap -e JMAP_MCP_URL=https://jmap.example.com -e JMAP_MCP_TOKEN_FILE=$HOME/.config/jmap-mcp/token -- jmap-mcp
```

### Claude Desktop

The extension needs no configuration file. To use a binary instead, add the server to `claude_desktop_config.json`, with the full path to `jmap-mcp`:

```json
{
  "mcpServers": {
    "jmap": {
      "command": "jmap-mcp",
      "env": {
        "JMAP_MCP_URL": "https://jmap.example.com",
        "JMAP_MCP_TOKEN_FILE": "/Users/me/.config/jmap-mcp/token"
      }
    }
  }
}
```

### Remote over HTTP

Set `JMAP_MCP_HTTP_LISTEN` to serve MCP over streamable HTTP instead of stdio, for example to add the server to claude.ai as a custom connector. Put a TLS reverse proxy in front of it.

```sh
JMAP_MCP_HTTP_LISTEN=127.0.0.1:8080
JMAP_MCP_HTTP_RESOURCE=https://jmap.example.com/mcp
JMAP_MCP_HTTP_AUTHORIZATION_SERVER=https://jmap.example.com
JMAP_MCP_HTTP_ALLOWED_CLIENTS=<client ID from the log>
JMAP_MCP_HTTP_ALLOWED_USERS=me@example.com
```

Every request needs an OAuth access token from the authorization server. The server will not start unless every setting above is set. jmap-mcp publishes OAuth protected resource metadata (RFC 9728) so that clients find the authorization server. It asks the authorization server about each token through token introspection (RFC 7662), and it sends the token itself as the credential. Stalwart accepts this, but other authorization servers can ask for client credentials, which jmap-mcp does not send yet.

Stalwart issues tokens only for resources on its own host. Serve jmap-mcp under a path of the Stalwart host, as in the example. The reverse proxy must send that path and `/.well-known/oauth-protected-resource/mcp` to jmap-mcp.

To pass, a token must be active and unexpired, and its client ID and user name must be on the lists. If the token names an audience, the audience must be the resource URL. Stalwart tokens name no audience, so the client list is what stops a token issued to another app, such as a mail client. If the server refuses a client, it logs the client ID. Add the ID to the list. Claude identifies itself with a client ID metadata document, so its client ID is a URL that stays the same.

Every allowed user can use every configured connection. JMAP requests use the configured credentials, never the caller's token. Confirmation tokens work only for the user who asked for them. The caller's token also works directly against the JMAP server. The read-only mode, the tool list and send approval do not limit a client that uses it there.

## Tools

| Tool | Needs | Changes data |
| --- | --- | --- |
| `list_accounts` | | No |
| `list_mailboxes` | Mail | No |
| `create_mailbox` | Mail | Yes |
| `update_mailbox` | Mail | Yes |
| `delete_mailbox` | Mail | Yes |
| `search_emails` | Mail | No |
| `get_email` | Mail | No |
| `get_thread` | Mail | No |
| `get_attachment` | Mail | No |
| `update_emails` | Mail | Yes |
| `move_emails` | Mail | Yes |
| `delete_emails` | Mail | Yes |
| `create_draft` | Mail | Yes |
| `upload_attachment` | Mail | Yes |
| `list_identities` | Submission | No |
| `send_draft` | Submission | Yes |
| `list_scheduled` | Submission | No |
| `cancel_scheduled` | Submission | Yes |
| `get_vacation` | Vacation response | No |
| `set_vacation` | Vacation response | Yes |
| `list_sieve_scripts` | Sieve | No |
| `save_sieve_script` | Sieve | Yes |
| `activate_sieve_script` | Sieve | Yes |
| `delete_sieve_script` | Sieve | Yes |
| `list_calendars` | Calendars | No |
| `create_calendar` | Calendars | Yes |
| `update_calendar` | Calendars | Yes |
| `delete_calendar` | Calendars | Yes |
| `search_events` | Calendars | No |
| `get_event` | Calendars | No |
| `create_event` | Calendars | Yes |
| `update_event` | Calendars | Yes |
| `delete_event` | Calendars | Yes |
| `list_address_books` | Contacts | No |
| `create_address_book` | Contacts | Yes |
| `update_address_book` | Contacts | Yes |
| `delete_address_book` | Contacts | Yes |
| `search_contacts` | Contacts | No |
| `get_contact` | Contacts | No |
| `create_contact` | Contacts | Yes |
| `update_contact` | Contacts | Yes |
| `delete_contact` | Contacts | Yes |
| `get_availability` | Principal availability | No |
| `rsvp_event` | Calendars | Yes |

### Sending

To reply or forward, call `create_draft` with `in_reply_to_id` or `forward_id`, then call `send_draft`.

To send later, give `send_draft` a `send_at` time. If the account does not advertise `maxDelayedSend`, `send_draft` refuses the time. A cancelled send goes back to the drafts mailbox.

If your client supports MCP form elicitation, the server asks you to approve each message. The prompt shows the sender, recipients, subject, attachments and the start of the body. Other clients get a preview and a one-time token from the first `send_draft` call. The token works once, for that draft only, for ten minutes. The model can make the second call by itself, so in these clients your client's tool approval is the only approval step. Read the preview, then approve the second call. Do not let your client approve `send_draft` calls automatically.

`rsvp_event` emails the organizer, so it asks for approval in the same way. `set_vacation` and Sieve scripts that reply or redirect make the server send mail later, with no approval step.

### Calendars

Events are JSCalendar objects. Give `start` as a local time and the zone in `timeZone`. JSCalendar 2.0 servers ignore the RFC 8984 `recurrenceRules` list, so the server turns a list with one rule into `recurrenceRule` and refuses longer lists. To change or delete one occurrence of a repeating event, give its start as `recurrence_id`. The event tools send no invitations or cancellations.

## Development

You need Rust, [uv](https://docs.astral.sh/uv/), Docker and [prek](https://prek.j178.dev).

```sh
prek install
cargo test
cargo build
uv run pytest
uv run pytest tests/cyrus
```

The integration suite starts Stalwart in Docker on ports 443 and 10143. It tests each tool's effect with an independent IMAP client. When a tool has no integration test, the suite fails.

The Cyrus suite starts the Cyrus test server in Docker on ports 8080 and 8143. It runs the main mail, calendar and contact tools against a second server.

## License

Licensed under either of Apache-2.0 or MIT, at your option.
