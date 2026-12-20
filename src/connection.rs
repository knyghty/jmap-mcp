//! Connections to JMAP servers.

use crate::config::{Auth, ConnectionSettings};
use anyhow::{Context as _, bail};
use core::time::Duration;
use jmap_client::client::{Client, Credentials};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use reqwest::{header::CONTENT_TYPE, redirect::Policy};
use url::Url;

/// Time limit for one JMAP HTTP request.
const TIMEOUT: Duration = Duration::from_secs(60);

/// Most redirects one download follows.
const MAX_REDIRECTS: usize = 5;

/// An authenticated JMAP client and the name tools use for it.
pub struct Connection {
    /// The JMAP client, which holds the session.
    pub client: Client,
    /// HTTP client for blob downloads, with the same TLS settings as the JMAP client.
    pub http: reqwest::Client,
    /// Connection name from the configuration.
    pub name: String,
}

impl Connection {
    /// Returns one property of an account capability, read from the raw session.
    ///
    /// The typed session cannot parse some capabilities, such as the RFC 8621 form of
    /// `submissionExtensions`, so it drops them.
    ///
    /// # Errors
    ///
    /// Fails if the session request fails or its body is not JSON.
    pub async fn account_capability(
        &self,
        account_id: &str,
        capability: &str,
        property: &str,
    ) -> anyhow::Result<Option<serde_json::Value>> {
        let mut headers = self.client.headers().clone();
        headers.remove(CONTENT_TYPE);
        let body = self
            .http
            .get(self.client.session_url())
            .headers(headers)
            .send()
            .await
            .context("session request failed")?
            .error_for_status()
            .context("the server refused the session request")?
            .bytes()
            .await
            .context("session response broke off")?;
        let session: serde_json::Value =
            serde_json::from_slice(&body).context("the session is not JSON")?;
        Ok(session
            .get("accounts")
            .and_then(|accounts| accounts.get(account_id))
            .and_then(|account| account.get("accountCapabilities"))
            .and_then(|capabilities| capabilities.get(capability))
            .and_then(|found| found.get(property))
            .cloned())
    }

    /// Calls one JMAP method that the typed client does not know, and returns its arguments.
    ///
    /// # Errors
    ///
    /// Fails if the request fails, the server answers with a method error, or the reply is not
    /// a JMAP response.
    pub async fn call(
        &self,
        using: &[&str],
        method: &str,
        arguments: serde_json::Value,
    ) -> anyhow::Result<serde_json::Value> {
        let body = serde_json::json!({
            "using": using,
            "methodCalls": [[method, arguments, "0"]],
        });
        let bytes = self
            .http
            .post(self.client.session().api_url())
            .headers(self.client.headers().clone())
            .header(CONTENT_TYPE, "application/json")
            .body(serde_json::to_vec(&body)?)
            .send()
            .await
            .context("JMAP request failed")?
            .error_for_status()
            .context("the server refused the JMAP request")?
            .bytes()
            .await
            .context("JMAP response broke off")?;
        let reply: serde_json::Value =
            serde_json::from_slice(&bytes).context("the JMAP response is not JSON")?;
        let Some([name, answer, _]) = reply
            .get("methodResponses")
            .and_then(|responses| responses.get(0))
            .and_then(serde_json::Value::as_array)
            .map(Vec::as_slice)
        else {
            bail!("the server sent no method response");
        };
        if name == "error" {
            bail!(
                "{}: {}",
                answer
                    .get("type")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("error"),
                answer
                    .get("description")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("")
            );
        }
        Ok(answer.clone())
    }

    /// Downloads a blob of at most `limit` bytes from any account of this connection.
    ///
    /// # Errors
    ///
    /// Fails if the server refuses the download, the transfer breaks, or the blob is too big.
    pub async fn download(
        &self,
        account_id: &str,
        blob_id: &str,
        limit: usize,
    ) -> anyhow::Result<Vec<u8>> {
        let session = self.client.session();
        let url = expand_download_url(
            session.download_url(),
            account_id,
            blob_id,
            "blob",
            "application/octet-stream",
        );
        let mut headers = self.client.headers().clone();
        headers.remove(CONTENT_TYPE);
        let response = self
            .http
            .get(&url)
            .headers(headers)
            .send()
            .await
            .context("download request failed")?
            .error_for_status()
            .context("the server refused the download")?;
        read_limited(response, limit).await
    }
}

/// Reads a response body, stopping as soon as it passes `limit` bytes.
///
/// # Errors
///
/// Fails if the body is longer than `limit` or the transfer breaks.
async fn read_limited(mut response: reqwest::Response, limit: usize) -> anyhow::Result<Vec<u8>> {
    let too_big = || anyhow::anyhow!("the blob has more than the limit of {limit} bytes");
    if response
        .content_length()
        .is_some_and(|length| length > u64::try_from(limit).unwrap_or(u64::MAX))
    {
        return Err(too_big());
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.context("download broke off")? {
        if bytes.len().saturating_add(chunk.len()) > limit {
            return Err(too_big());
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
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
        let http = http_client(entry.accept_invalid_certs)?;
        connections.push(Connection {
            client,
            http,
            name: entry.name.clone(),
        });
    }
    Ok(connections)
}

/// Expands the RFC 6570 level 1 variables of a JMAP download URL template.
fn expand_download_url(
    template: &str,
    account_id: &str,
    blob_id: &str,
    name: &str,
    content_type: &str,
) -> String {
    [
        ("accountId", account_id),
        ("blobId", blob_id),
        ("name", name),
        ("type", content_type),
    ]
    .into_iter()
    .fold(template.to_owned(), |url, (variable, value)| {
        url.replace(
            &format!("{{{variable}}}"),
            &utf8_percent_encode(value, NON_ALPHANUMERIC).to_string(),
        )
    })
}

/// Builds the HTTP client for downloads, which follows redirects only within the same host.
fn http_client(accept_invalid_certs: bool) -> anyhow::Result<reqwest::Client> {
    reqwest::Client::builder()
        .timeout(TIMEOUT)
        .danger_accept_invalid_certs(accept_invalid_certs)
        .redirect(Policy::custom(|attempt| {
            let same_host =
                attempt.previous().first().and_then(Url::host_str) == attempt.url().host_str();
            if attempt.previous().len() > MAX_REDIRECTS || !same_host {
                attempt.stop()
            } else {
                attempt.follow()
            }
        }))
        .build()
        .context("failed to build the HTTP client")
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
    use super::{expand_download_url, read_limited, server_root};
    use std::{
        io::{Read as _, Write as _},
        net::TcpListener,
        thread,
    };

    #[tokio::test]
    async fn download_without_length_stops_at_the_limit() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0_u8; 1024];
            assert!(stream.read(&mut request).unwrap() > 0);
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n")
                .unwrap();
            let chunk = [b'x'; 1024];
            for _ in 0_u8..64 {
                if stream.write_all(b"400\r\n").is_err()
                    || stream.write_all(&chunk).is_err()
                    || stream.write_all(b"\r\n").is_err()
                {
                    return;
                }
            }
        });
        let response = reqwest::get(format!("http://{address}/")).await.unwrap();
        assert!(response.content_length().is_none());
        let failure = read_limited(response, 4096).await.unwrap_err();
        assert!(failure.to_string().contains("limit"));
    }

    #[test]
    fn download_template_is_expanded_and_encoded() {
        let url = expand_download_url(
            "https://h/download/{accountId}/{blobId}/{name}?accept={type}",
            "a1",
            "b/2",
            "report.pdf",
            "application/pdf",
        );
        assert_eq!(
            url,
            "https://h/download/a1/b%2F2/report%2Epdf?accept=application%2Fpdf"
        );
    }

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
