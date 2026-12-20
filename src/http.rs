//! The streamable HTTP transport, which admits OAuth access tokens that the authorization
//! server vouches for through token introspection (RFC 7662).

use crate::{config::HttpSettings, server::JmapServer};
use alloc::sync::Arc;
use anyhow::{Context as _, bail};
use bytes::Bytes;
use chrono::Utc;
use core::{convert::Infallible, time::Duration};
use http::{HeaderMap, Method, Request, Response, StatusCode, header};
use http_body_util::{BodyExt as _, Full, combinators::BoxBody};
use hyper::{body::Incoming, service::service_fn};
use hyper_util::{
    rt::{TokioExecutor, TokioIo},
    server::conn::auto::Builder,
};
use rmcp::transport::streamable_http_server::{
    StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::{net::TcpListener, signal::ctrl_c, time::sleep};
use url::{Url, form_urlencoded};

/// How long to wait after a failed accept, such as when no file descriptor is free.
const ACCEPT_BACKOFF: Duration = Duration::from_millis(100);

/// How long the authorization server has to answer an introspection request.
const INTROSPECTION_TIMEOUT: Duration = Duration::from_secs(10);

/// The user that the access token of a request was issued to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Subject(pub String);

/// The audience of a token: one resource or several.
#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum Audience {
    /// Several resources.
    Many(Vec<String>),
    /// One resource.
    One(String),
}

/// What the authorization server says about a token.
#[derive(Debug, Default, Deserialize)]
struct Introspection {
    /// Whether the token is valid now.
    #[serde(default)]
    active: bool,
    /// Resources the token is for.
    aud: Option<Audience>,
    /// Client the token was issued to.
    client_id: Option<String>,
    /// Expiry time as a Unix timestamp.
    exp: Option<i64>,
    /// Issuer of the token.
    iss: Option<String>,
    /// User the token was issued to.
    username: Option<String>,
}

/// Why a request is refused.
#[derive(Debug, PartialEq, Eq)]
enum Refusal {
    /// The token is valid, but its client or user is not allowed.
    Forbidden,
    /// The token is missing, unknown, expired or for another resource.
    Unauthorized,
    /// The authorization server did not answer.
    Unavailable,
}

/// Decides which requests reach the MCP service.
struct Gate {
    /// HTTP client for introspection.
    client: reqwest::Client,
    /// Introspection endpoint of the authorization server.
    introspection: String,
    /// Protected resource metadata document (RFC 9728).
    metadata: Bytes,
    /// Path of the metadata document.
    metadata_path: String,
    /// URL of the metadata document.
    metadata_url: String,
    /// Path of the MCP endpoint.
    path: String,
    /// The settings.
    settings: HttpSettings,
}

impl Gate {
    /// Returns the user of the request's bearer token if the request may proceed.
    async fn admit(&self, headers: &HeaderMap) -> Result<Subject, Refusal> {
        let token = headers
            .get(header::AUTHORIZATION)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.split_once(' '))
            .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("bearer"))
            .map(|(_, token)| token.trim())
            .filter(|token| !token.is_empty())
            .ok_or(Refusal::Unauthorized)?;
        let body = form_urlencoded::Serializer::new(String::new())
            .append_pair("token", token)
            .append_pair("token_type_hint", "access_token")
            .finish();
        let response = self
            .client
            .post(&self.introspection)
            .bearer_auth(token)
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(body)
            .send()
            .await;
        let bytes = match response {
            Ok(found) if found.status().is_success() => found.bytes().await.unwrap_or_default(),
            Ok(found) if found.status().is_client_error() => return Err(Refusal::Unauthorized),
            Ok(found) => {
                tracing::warn!("token introspection answered {}", found.status());
                return Err(Refusal::Unavailable);
            }
            Err(failure) => {
                tracing::warn!("token introspection failed: {failure}");
                return Err(Refusal::Unavailable);
            }
        };
        let introspection = serde_json::from_slice(&bytes).unwrap_or_default();
        self.check(&introspection, Utc::now().timestamp())
            .map(Subject)
    }

    /// Returns the user of a token if the token is for this server, from an allowed client
    /// and for an allowed user.
    fn check(&self, token: &Introspection, now: i64) -> Result<String, Refusal> {
        let settings = &self.settings;
        let resource = settings.resource.as_str();
        let for_here = match &token.aud {
            None => true,
            Some(Audience::One(audience)) => audience == resource,
            Some(Audience::Many(audiences)) => {
                audiences.iter().any(|audience| audience == resource)
            }
        };
        let valid = token.active
            && token.exp.is_some_and(|expiry| expiry > now)
            && token
                .iss
                .as_ref()
                .is_none_or(|issuer| *issuer == settings.authorization_server)
            && for_here;
        if !valid {
            return Err(Refusal::Unauthorized);
        }
        let client = token
            .client_id
            .as_ref()
            .is_some_and(|id| settings.allowed_clients.contains(id));
        match &token.username {
            Some(user) if client && settings.allowed_users.contains(user) => Ok(user.clone()),
            _ => {
                tracing::warn!(
                    "refused client {:?} for user {:?}: not on the allowed lists",
                    token.client_id,
                    token.username
                );
                Err(Refusal::Forbidden)
            }
        }
    }

    /// Returns the answer to a refused request.
    fn refuse(&self, refusal: &Refusal) -> Response<BoxBody<Bytes, Infallible>> {
        let (status, challenge) = match refusal {
            Refusal::Forbidden => (StatusCode::FORBIDDEN, None),
            Refusal::Unauthorized => (
                StatusCode::UNAUTHORIZED,
                Some(format!(
                    "Bearer resource_metadata=\"{}\"",
                    self.metadata_url
                )),
            ),
            Refusal::Unavailable => (StatusCode::SERVICE_UNAVAILABLE, None),
        };
        let mut response = Response::new(Full::new(Bytes::new()).boxed());
        *response.status_mut() = status;
        if let Some(value) = challenge.and_then(|text| text.parse().ok()) {
            response
                .headers_mut()
                .insert(header::WWW_AUTHENTICATE, value);
        }
        response
    }
}

/// Serves MCP over streamable HTTP until an interrupt signal arrives.
///
/// # Errors
///
/// Fails if the resource URL is invalid, the authorization server has no introspection
/// endpoint, or the address cannot be bound.
pub async fn serve(handler: JmapServer, settings: HttpSettings) -> anyhow::Result<()> {
    let resource = Url::parse(&settings.resource).context("the resource URL is invalid")?;
    let Some(host) = resource.host_str() else {
        bail!("the resource URL has no host");
    };
    let port = resource.port_or_known_default().unwrap_or_default();
    let path = resource.path().to_owned();
    let suffix = if path == "/" { "" } else { path.as_str() };
    let metadata_path = format!("/.well-known/oauth-protected-resource{suffix}");
    let client = reqwest::Client::builder()
        .danger_accept_invalid_certs(settings.accept_invalid_certs)
        .timeout(INTROSPECTION_TIMEOUT)
        .build()?;
    let introspection = introspection_endpoint(&client, &settings.authorization_server).await?;
    let metadata = serde_json::to_vec(&json!({
        "resource": settings.resource,
        "authorization_servers": [settings.authorization_server],
        "bearer_methods_supported": ["header"],
    }))?;
    let config = StreamableHttpServerConfig::default()
        .with_allowed_hosts([host.to_owned(), format!("{host}:{port}")])
        .with_allowed_origins([format!("{}://{host}:{port}", resource.scheme())]);
    let service = Arc::new(StreamableHttpService::new(
        move || Ok(handler.clone()),
        Arc::new(LocalSessionManager::default()),
        config,
    ));
    let gate = Arc::new(Gate {
        client,
        introspection,
        metadata: metadata.into(),
        metadata_url: format!("{}{metadata_path}", resource.origin().ascii_serialization()),
        metadata_path,
        path,
        settings,
    });
    let listener = TcpListener::bind(gate.settings.listen)
        .await
        .with_context(|| format!("failed to listen on {}", gate.settings.listen))?;
    tracing::info!("serving MCP on {}", gate.settings.listen);
    loop {
        let accepted = tokio::select! {
            accepted = listener.accept() => accepted,
            _ = ctrl_c() => return Ok(()),
        };
        let stream = match accepted {
            Ok((found, _)) => found,
            Err(failure) => {
                tracing::warn!("could not accept a connection: {failure}");
                sleep(ACCEPT_BACKOFF).await;
                continue;
            }
        };
        let connection_gate = Arc::clone(&gate);
        let connection_service = Arc::clone(&service);
        tokio::spawn(async move {
            let answer = service_fn(move |request| {
                let request_gate = Arc::clone(&connection_gate);
                let request_service = Arc::clone(&connection_service);
                async move {
                    Ok::<_, Infallible>(respond(&request_gate, &request_service, request).await)
                }
            });
            if let Err(failure) = Builder::new(TokioExecutor::new())
                .serve_connection(TokioIo::new(stream), answer)
                .await
            {
                tracing::debug!("HTTP connection ended: {failure}");
            }
        });
    }
}

/// Answers one HTTP request.
async fn respond(
    gate: &Gate,
    service: &StreamableHttpService<JmapServer, LocalSessionManager>,
    mut request: Request<Incoming>,
) -> Response<BoxBody<Bytes, Infallible>> {
    let path = request.uri().path();
    if path == gate.metadata_path && request.method() == Method::GET {
        let mut response = Response::new(Full::new(gate.metadata.clone()).boxed());
        if let Ok(value) = "application/json".parse() {
            response.headers_mut().insert(header::CONTENT_TYPE, value);
        }
        return response;
    }
    if path != gate.path {
        let mut response = Response::new(Full::new(Bytes::new()).boxed());
        *response.status_mut() = StatusCode::NOT_FOUND;
        return response;
    }
    match gate.admit(request.headers()).await {
        Ok(subject) => {
            request.extensions_mut().insert(subject);
            service.handle(request).await
        }
        Err(refusal) => gate.refuse(&refusal),
    }
}

/// Finds the introspection endpoint in the authorization server's metadata.
///
/// # Errors
///
/// Fails if neither metadata document (RFC 8414 or `OpenID` Connect) names the configured
/// issuer and an introspection endpoint.
async fn introspection_endpoint(client: &reqwest::Client, issuer: &str) -> anyhow::Result<String> {
    let parsed = Url::parse(issuer).context("the authorization server URL is invalid")?;
    let origin = parsed.origin().ascii_serialization();
    let tail = parsed.path().trim_end_matches('/');
    let candidates = [
        format!("{origin}/.well-known/oauth-authorization-server{tail}"),
        format!("{origin}{tail}/.well-known/openid-configuration"),
    ];
    for url in candidates {
        let Ok(response) = client.get(&url).send().await else {
            continue;
        };
        let Ok(bytes) = response.error_for_status().map(reqwest::Response::bytes) else {
            continue;
        };
        let Ok(metadata) = serde_json::from_slice::<Value>(&bytes.await?) else {
            continue;
        };
        if metadata.get("issuer").and_then(Value::as_str) != Some(issuer) {
            bail!("the authorization server metadata at {url} names another issuer");
        }
        if let Some(endpoint) = metadata
            .get("introspection_endpoint")
            .and_then(Value::as_str)
        {
            return Ok(endpoint.to_owned());
        }
    }
    bail!("the authorization server {issuer} publishes no introspection endpoint")
}

#[cfg(test)]
mod tests {
    use super::{Audience, Gate, Introspection, Refusal};
    use crate::config::HttpSettings;

    const NOW: i64 = 1_000;

    fn gate() -> Gate {
        Gate {
            client: reqwest::Client::new(),
            introspection: String::new(),
            metadata: bytes::Bytes::new(),
            metadata_path: String::new(),
            metadata_url: String::new(),
            path: String::new(),
            settings: HttpSettings {
                accept_invalid_certs: false,
                allowed_clients: vec!["claude".to_owned()],
                allowed_users: vec!["ada".to_owned()],
                authorization_server: "https://auth.example".to_owned(),
                listen: ([127, 0, 0, 1], 0).into(),
                resource: "https://mcp.example/mcp".to_owned(),
            },
        }
    }

    fn token() -> Introspection {
        Introspection {
            active: true,
            aud: None,
            client_id: Some("claude".to_owned()),
            exp: Some(NOW + 60),
            iss: None,
            username: Some("ada".to_owned()),
        }
    }

    fn check(token: &Introspection) -> Result<String, Refusal> {
        gate().check(token, NOW)
    }

    #[test]
    fn allowed_token_passes() {
        assert_eq!(check(&token()), Ok("ada".to_owned()));
        let audience = Introspection {
            aud: Some(Audience::Many(vec!["https://mcp.example/mcp".to_owned()])),
            iss: Some("https://auth.example".to_owned()),
            ..token()
        };
        assert_eq!(check(&audience), Ok("ada".to_owned()));
    }

    #[test]
    fn invalid_tokens_are_unauthorized() {
        let cases = [
            Introspection {
                active: false,
                ..token()
            },
            Introspection {
                exp: Some(NOW),
                ..token()
            },
            Introspection {
                exp: None,
                ..token()
            },
            Introspection {
                iss: Some("https://other.example".to_owned()),
                ..token()
            },
            Introspection {
                aud: Some(Audience::One("https://other.example".to_owned())),
                ..token()
            },
        ];
        for case in cases {
            assert_eq!(check(&case), Err(Refusal::Unauthorized));
        }
    }

    #[test]
    fn other_clients_and_users_are_forbidden() {
        let cases = [
            Introspection {
                client_id: Some("mail-app".to_owned()),
                ..token()
            },
            Introspection {
                client_id: None,
                ..token()
            },
            Introspection {
                username: Some("bob".to_owned()),
                ..token()
            },
            Introspection {
                username: None,
                ..token()
            },
        ];
        for case in cases {
            assert_eq!(check(&case), Err(Refusal::Forbidden));
        }
    }
}
