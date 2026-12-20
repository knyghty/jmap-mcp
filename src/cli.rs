//! Command-line flags and environment variables.

use clap::Parser;
use core::net::SocketAddr;
use std::path::PathBuf;

/// Command-line interface of `jmap-mcp`.
#[derive(Debug, Parser)]
#[command(version, about)]
pub struct Cli {
    /// Path of a TOML configuration file.
    #[arg(long, env = "JMAP_MCP_CONFIG")]
    pub config: Option<PathBuf>,
    /// Accept any TLS certificate from the JMAP server and the authorization server. Use it only to test against a server with a self-signed certificate.
    #[arg(long, env = "JMAP_MCP_DANGER_ACCEPT_INVALID_CERTS")]
    pub danger_accept_invalid_certs: bool,
    /// Comma-separated OAuth client IDs that may call the HTTP transport.
    #[arg(long, env = "JMAP_MCP_HTTP_ALLOWED_CLIENTS", value_delimiter = ',')]
    pub http_allowed_clients: Vec<String>,
    /// Comma-separated user names, as the authorization server reports them, that may call the HTTP transport.
    #[arg(long, env = "JMAP_MCP_HTTP_ALLOWED_USERS", value_delimiter = ',')]
    pub http_allowed_users: Vec<String>,
    /// Issuer URL of the OAuth authorization server for the HTTP transport.
    #[arg(long, env = "JMAP_MCP_HTTP_AUTHORIZATION_SERVER")]
    pub http_authorization_server: Option<String>,
    /// Address to serve MCP over streamable HTTP on, such as 127.0.0.1:8080. Omit it to use stdio.
    #[arg(long, env = "JMAP_MCP_HTTP_LISTEN")]
    pub http_listen: Option<SocketAddr>,
    /// Public URL of the HTTP endpoint, such as <https://mcp.example.com/mcp>.
    #[arg(long, env = "JMAP_MCP_HTTP_RESOURCE")]
    pub http_resource: Option<String>,
    /// Name of the connection that the flags below define.
    #[arg(long, env = "JMAP_MCP_NAME", default_value = "default")]
    pub name: String,
    /// Password for HTTP Basic authentication.
    #[arg(long, env = "JMAP_MCP_PASSWORD", hide_env_values = true)]
    pub password: Option<String>,
    /// Command whose standard output is the password.
    #[arg(long, env = "JMAP_MCP_PASSWORD_COMMAND")]
    pub password_command: Option<String>,
    /// File that contains the password.
    #[arg(long, env = "JMAP_MCP_PASSWORD_FILE")]
    pub password_file: Option<PathBuf>,
    /// Hide every tool that changes data.
    #[arg(long, env = "JMAP_MCP_READ_ONLY")]
    pub read_only: bool,
    /// Send without asking the user to approve each message.
    #[arg(long, env = "JMAP_MCP_SKIP_SEND_CONFIRMATION")]
    pub skip_send_confirmation: bool,
    /// Bearer token, such as an OAuth access token or an API token.
    #[arg(long, env = "JMAP_MCP_TOKEN", hide_env_values = true)]
    pub token: Option<String>,
    /// Command whose standard output is the bearer token.
    #[arg(long, env = "JMAP_MCP_TOKEN_COMMAND")]
    pub token_command: Option<String>,
    /// File that contains the bearer token.
    #[arg(long, env = "JMAP_MCP_TOKEN_FILE")]
    pub token_file: Option<PathBuf>,
    /// Comma-separated tool names to expose. A trailing `*` matches a prefix.
    #[arg(long, env = "JMAP_MCP_TOOLS", value_delimiter = ',')]
    pub tools: Vec<String>,
    /// JMAP server URL: the session URL or the server origin.
    #[arg(long, env = "JMAP_MCP_URL")]
    pub url: Option<String>,
    /// User name for HTTP Basic authentication.
    #[arg(long, env = "JMAP_MCP_USERNAME")]
    pub username: Option<String>,
}
