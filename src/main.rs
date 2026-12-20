//! An MCP server for mail, calendars and contacts on any JMAP server.

extern crate alloc;

mod account;
mod capability;
mod cli;
mod config;
mod confirm;
mod connection;
mod error;
mod http;
mod jscalendar;
mod mail;
mod policy;
mod quote;
mod secret;
mod server;
mod tools;

use anyhow::Context as _;
use clap::Parser as _;
use rmcp::{ServiceExt as _, transport::stdio};
use std::io::stderr;
use tracing_subscriber::EnvFilter;

/// Parses the command line, connects to every configured JMAP server and serves MCP over
/// streamable HTTP or stdio.
#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_env("JMAP_MCP_LOG").unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .with_writer(stderr)
        .init();
    let arguments = cli::Cli::parse();
    let settings = config::Settings::load(&arguments)?;
    let connections = connection::connect_all(&settings.connections).await?;
    let handler = server::JmapServer::new(connections, &settings.policy, settings.confirm_sends);
    if let Some(http_settings) = settings.http {
        return http::serve(handler, http_settings).await;
    }
    handler
        .serve(stdio())
        .await
        .context("failed to start the MCP stdio transport")?
        .waiting()
        .await
        .context("the MCP session ended with an error")?;
    Ok(())
}
