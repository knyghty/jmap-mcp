//! Connections to JMAP servers.

use crate::config::{Auth, ConnectionSettings};
use anyhow::{Context as _, bail};
use core::time::Duration;
use jmap_client::client::{Client, Credentials};
use url::Url;

/// Time limit for one JMAP HTTP request.
const TIMEOUT: Duration = Duration::from_secs(60);

/// An authenticated JMAP client and the name tools use for it.
pub struct Connection {
    /// The JMAP client, which holds the session.
    pub client: Client,
    /// Connection name from the configuration.
    pub name: String,
}

/// Connects to every configured server, in order.
///
/// # Errors
///
/// Fails if a secret cannot be read or a server refuses the session request.
pub async fn connect_all(settings: &[ConnectionSettings]) -> anyhow::Result<Vec<Connection>> {
    let mut connections = Vec::with_capacity(settings.len());
    for entry in settings {
        let client = connect(entry)
            .await
            .with_context(|| format!("connection {}", entry.name))?;
        tracing::info!(connection = %entry.name, username = %client.session().username(), "connected");
        connections.push(Connection {
            client,
            name: entry.name.clone(),
        });
    }
    Ok(connections)
}

/// Opens one JMAP session.
async fn connect(settings: &ConnectionSettings) -> anyhow::Result<Client> {
    let credentials = match &settings.auth {
        Auth::Basic { password, username } => {
            Credentials::basic(username, &password.resolve().await?)
        }
        Auth::Bearer { token } => Credentials::bearer(token.resolve().await?),
    };
    let (root, host) = server_root(&settings.url)?;
    if settings.accept_invalid_certs {
        tracing::warn!(connection = %settings.name, "TLS certificate checks are off for this connection");
    }
    Client::new()
        .credentials(credentials)
        .timeout(TIMEOUT)
        .accept_invalid_certs(settings.accept_invalid_certs)
        .follow_redirects([host])
        .connect(&root)
        .await
        .with_context(|| format!("failed to open a JMAP session at {root}"))
}

/// Returns the server origin, which the client extends with `/.well-known/jmap`, and its host.
fn server_root(url: &str) -> anyhow::Result<(String, String)> {
    let parsed = Url::parse(url).with_context(|| format!("invalid URL {url}"))?;
    let Some(host) = parsed.host_str() else {
        bail!("the URL {url} has no host");
    };
    if !matches!(parsed.scheme(), "https" | "http") {
        bail!("the URL {url} must use https or http");
    }
    let origin = parsed.origin().ascii_serialization();
    Ok((origin, host.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::server_root;

    #[test]
    fn session_url_reduces_to_origin() {
        let (root, host) = server_root("https://mail.example.com/jmap/session").unwrap();
        assert_eq!(root, "https://mail.example.com");
        assert_eq!(host, "mail.example.com");
    }

    #[test]
    fn port_is_kept() {
        let (root, _) = server_root("http://localhost:8080/.well-known/jmap").unwrap();
        assert_eq!(root, "http://localhost:8080");
    }

    #[test]
    fn other_schemes_are_rejected() {
        server_root("ftp://example.com").unwrap_err();
    }
}
