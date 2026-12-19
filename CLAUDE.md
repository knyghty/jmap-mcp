# CLAUDE.md

- No `//` comments. Doc comments follow rustdoc conventions: a one-line summary, then `# Errors` where it fails.
- No `#[allow]` or `#[expect]` in code. Cargo.toml may allow a lint only for an opposing pair or a maintainer-approved exception, each listed there.
- The default path follows the RFCs. Put server-specific behavior behind a quirk detected from the session, never as the default.
- Nothing about a particular deployment, host, account or person goes in this repo.
- Every tool needs a `ToolSpec`, matching annotations, and an integration test that checks its effect with an independent client (IMAP, CalDAV or CardDAV).
- Helper scripts are typed Python, not shell.
- Live tests touch only objects they created and never send mail to addresses they did not create.
- One concern per PR.
