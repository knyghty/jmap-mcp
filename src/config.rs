//! Settings merged from the configuration file, environment variables and flags.

use crate::{cli::Cli, policy::Policy, secret::Secret};
use alloc::collections::BTreeSet;
use anyhow::{Context as _, bail};
use core::net::SocketAddr;
use serde::Deserialize;
use std::{
    env, fs,
    path::{Path, PathBuf},
};

/// How a connection authenticates to its JMAP server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Auth {
    /// HTTP Basic authentication with a user name and a password or app password.
    Basic {
        /// Password source.
        password: Secret,
        /// User name.
        username: String,
    },
    /// Bearer token authentication.
    Bearer {
        /// Token source.
        token: Secret,
    },
}

/// One JMAP server login.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectionSettings {
    /// Accept any TLS certificate from the server.
    pub accept_invalid_certs: bool,
    /// Credentials for the server.
    pub auth: Auth,
    /// Name that tools use to address this connection.
    pub name: String,
    /// Session URL or server origin.
    pub url: String,
}

/// Settings of the streamable HTTP transport.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HttpSettings {
    /// Accept any TLS certificate from the authorization server.
    pub accept_invalid_certs: bool,
    /// OAuth client IDs that may call the server.
    pub allowed_clients: Vec<String>,
    /// User names that may call the server.
    pub allowed_users: Vec<String>,
    /// Issuer URL of the authorization server.
    pub authorization_server: String,
    /// Address to listen on.
    pub listen: SocketAddr,
    /// Public URL of the endpoint, without a trailing slash.
    pub resource: String,
}

/// The HTTP transport as written in the configuration file.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileHttp {
    /// OAuth client IDs that may call the server.
    #[serde(default)]
    allowed_clients: Vec<String>,
    /// User names that may call the server.
    #[serde(default)]
    allowed_users: Vec<String>,
    /// Issuer URL of the authorization server.
    authorization_server: Option<String>,
    /// Address to listen on.
    listen: Option<SocketAddr>,
    /// Public URL of the endpoint.
    resource: Option<String>,
}

/// A connection as written in the configuration file.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileConnection {
    /// Accept any TLS certificate from the server.
    #[serde(default)]
    danger_accept_invalid_certs: bool,
    /// Connection name.
    name: String,
    /// Literal password.
    password: Option<String>,
    /// Command that prints the password.
    password_command: Option<String>,
    /// File that holds the password.
    password_file: Option<PathBuf>,
    /// Literal bearer token.
    token: Option<String>,
    /// Command that prints the bearer token.
    token_command: Option<String>,
    /// File that holds the bearer token.
    token_file: Option<PathBuf>,
    /// Session URL or server origin.
    url: String,
    /// User name for Basic authentication.
    username: Option<String>,
}

/// The configuration file.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileSettings {
    /// Connections to JMAP servers.
    #[serde(default)]
    connections: Vec<FileConnection>,
    /// The HTTP transport.
    #[serde(default)]
    http: FileHttp,
    /// Hide every tool that changes data.
    read_only: Option<bool>,
    /// Send without asking the user to approve each message.
    skip_send_confirmation: Option<bool>,
    /// Tool allowlist.
    tools: Option<Vec<String>>,
}

/// Credential fields shared by flags and the configuration file.
struct CredentialFields {
    /// Literal password.
    password: Option<String>,
    /// Command that prints the password.
    password_command: Option<String>,
    /// File that holds the password.
    password_file: Option<PathBuf>,
    /// Literal bearer token.
    token: Option<String>,
    /// Command that prints the bearer token.
    token_command: Option<String>,
    /// File that holds the bearer token.
    token_file: Option<PathBuf>,
    /// User name for Basic authentication.
    username: Option<String>,
}

/// The effective settings of a run.
#[derive(Debug)]
pub struct Settings {
    /// Whether the user must approve each message before it is sent.
    pub confirm_sends: bool,
    /// Every connection, in configuration order.
    pub connections: Vec<ConnectionSettings>,
    /// The HTTP transport, or `None` for stdio.
    pub http: Option<HttpSettings>,
    /// Which tools the server exposes.
    pub policy: Policy,
}

impl CredentialFields {
    /// Builds the authentication method from the credential fields.
    ///
    /// An empty value counts as unset, as when a form leaves a field blank.
    fn into_auth(self, connection: &str) -> anyhow::Result<Auth> {
        let token = one_secret(
            present(self.token),
            self.token_file,
            present(self.token_command),
        )
        .with_context(|| format!("connection {connection}: more than one token source"))?;
        let password = one_secret(
            present(self.password),
            self.password_file,
            present(self.password_command),
        )
        .with_context(|| format!("connection {connection}: more than one password source"))?;
        match (token, password, present(self.username)) {
            (Some(found), None, None) => Ok(Auth::Bearer { token: found }),
            (None, Some(found), Some(username)) => Ok(Auth::Basic {
                password: found,
                username,
            }),
            (None, Some(_), None) => bail!("connection {connection}: a password needs a username"),
            (None, None, _) => {
                bail!("connection {connection}: give a token or a username and password")
            }
            (Some(_), Some(_), _) | (Some(_), None, Some(_)) => {
                bail!("connection {connection}: give a token or a username and password, not both")
            }
        }
    }
}

impl Settings {
    /// Builds the settings from the command line and the configuration file it names.
    ///
    /// # Errors
    ///
    /// Fails if the configuration file is invalid or no connection is configured.
    pub fn load(cli: &Cli) -> anyhow::Result<Self> {
        let file = match cli.config.clone().or_else(default_config_path) {
            Some(path) => read_file(&path)?,
            None => FileSettings::default(),
        };
        let mut connections = Vec::new();
        for entry in file.connections {
            let name = entry.name.clone();
            let url = entry.url.clone();
            let auth = CredentialFields {
                password: entry.password,
                password_command: entry.password_command,
                password_file: entry.password_file,
                token: entry.token,
                token_command: entry.token_command,
                token_file: entry.token_file,
                username: entry.username,
            }
            .into_auth(&name)?;
            connections.push(ConnectionSettings {
                accept_invalid_certs: entry.danger_accept_invalid_certs,
                auth,
                name,
                url,
            });
        }
        if let Some(url) = cli.url.clone() {
            let auth = CredentialFields {
                password: cli.password.clone(),
                password_command: cli.password_command.clone(),
                password_file: cli.password_file.clone(),
                token: cli.token.clone(),
                token_command: cli.token_command.clone(),
                token_file: cli.token_file.clone(),
                username: cli.username.clone(),
            }
            .into_auth(&cli.name)?;
            connections.push(ConnectionSettings {
                accept_invalid_certs: cli.danger_accept_invalid_certs,
                auth,
                name: cli.name.clone(),
                url,
            });
        }
        if connections.is_empty() {
            bail!(
                "no JMAP server configured: pass --url or add a connection to the configuration file"
            );
        }
        let mut names = BTreeSet::new();
        for connection in &connections {
            if !names.insert(connection.name.as_str()) {
                bail!("two connections are named {}", connection.name);
            }
        }
        let tools = if cli.tools.is_empty() {
            file.tools.unwrap_or_default()
        } else {
            cli.tools.clone()
        };
        let policy = Policy::new(cli.read_only || file.read_only.unwrap_or(false), tools);
        Ok(Self {
            confirm_sends: !(cli.skip_send_confirmation
                || file.skip_send_confirmation.unwrap_or(false)),
            connections,
            http: http_settings(cli, file.http)?,
            policy,
        })
    }
}

/// Merges the HTTP transport settings, with flags before the file.
///
/// # Errors
///
/// Fails if the transport is half configured: every setting is required, so that no
/// unauthenticated listener can start.
fn http_settings(cli: &Cli, file: FileHttp) -> anyhow::Result<Option<HttpSettings>> {
    let pick = |flags: &[String], fallback: Vec<String>| {
        if flags.is_empty() {
            fallback
        } else {
            flags.to_vec()
        }
    };
    let allowed_clients = pick(&cli.http_allowed_clients, file.allowed_clients);
    let allowed_users = pick(&cli.http_allowed_users, file.allowed_users);
    let authorization_server = cli
        .http_authorization_server
        .clone()
        .or(file.authorization_server);
    let resource = cli.http_resource.clone().or(file.resource);
    let Some(listen) = cli.http_listen.or(file.listen) else {
        if allowed_clients.is_empty()
            && allowed_users.is_empty()
            && authorization_server.is_none()
            && resource.is_none()
        {
            return Ok(None);
        }
        bail!("the HTTP settings need a listen address");
    };
    let (Some(issuer), Some(url)) = (authorization_server, resource) else {
        bail!("the HTTP transport needs an authorization server and a resource URL");
    };
    if allowed_clients.is_empty() || allowed_users.is_empty() {
        bail!("the HTTP transport needs at least one allowed client and one allowed user");
    }
    Ok(Some(HttpSettings {
        accept_invalid_certs: cli.danger_accept_invalid_certs,
        allowed_clients,
        allowed_users,
        authorization_server: issuer,
        listen,
        resource: url.trim_end_matches('/').to_owned(),
    }))
}

/// Returns the default configuration file path if that file exists.
fn default_config_path() -> Option<PathBuf> {
    let base = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))?;
    let path = base.join("jmap-mcp").join("config.toml");
    path.is_file().then_some(path)
}

/// Returns the value unless it is empty.
fn present(value: Option<String>) -> Option<String> {
    value.filter(|text| !text.is_empty())
}

/// Returns at most one secret from the three possible sources.
fn one_secret(
    value: Option<String>,
    file: Option<PathBuf>,
    command: Option<String>,
) -> anyhow::Result<Option<Secret>> {
    let mut sources = [
        value.map(Secret::Value),
        file.map(Secret::File),
        command.map(Secret::Command),
    ]
    .into_iter()
    .flatten();
    let first = sources.next();
    if sources.next().is_some() {
        bail!("more than one source");
    }
    Ok(first)
}

/// Reads and parses the configuration file.
fn read_file(path: &Path) -> anyhow::Result<FileSettings> {
    let text =
        fs::read_to_string(path).with_context(|| format!("failed to read {}", path.display()))?;
    toml::from_str(&text).with_context(|| format!("failed to parse {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::{Auth, Settings};
    use crate::{cli::Cli, secret::Secret, tools::SPECS};
    use clap::Parser as _;
    use core::iter::once;
    use std::io::Write as _;

    fn cli(arguments: &[&str]) -> Cli {
        Cli::parse_from(once(&"jmap-mcp").chain(arguments))
    }

    #[test]
    fn flags_define_a_bearer_connection() {
        let settings =
            Settings::load(&cli(&["--url", "https://jmap.example.com", "--token", "t"])).unwrap();
        assert_eq!(settings.connections.len(), 1);
        assert_eq!(
            settings.connections[0].auth,
            Auth::Bearer {
                token: Secret::Value("t".to_owned())
            }
        );
    }

    #[test]
    fn password_needs_username() {
        let error = Settings::load(&cli(&[
            "--url",
            "https://jmap.example.com",
            "--password",
            "p",
        ]))
        .unwrap_err();
        assert!(error.to_string().contains("username"));
    }

    #[test]
    fn empty_fields_count_as_unset() {
        let settings = Settings::load(&cli(&[
            "--url",
            "https://jmap.example.com",
            "--token",
            "t",
            "--username",
            "",
            "--password",
            "",
        ]))
        .unwrap();
        assert_eq!(
            settings.connections[0].auth,
            Auth::Bearer {
                token: Secret::Value("t".to_owned())
            }
        );
    }

    #[test]
    fn token_and_password_conflict() {
        let arguments = [
            "--url",
            "u",
            "--token",
            "t",
            "--username",
            "a",
            "--password",
            "p",
        ];
        Settings::load(&cli(&arguments)).unwrap_err();
    }

    #[test]
    fn file_defines_several_connections() {
        let mut file = tempfile::NamedTempFile::new().unwrap();
        writeln!(
            file,
            "read_only = true\ntools = [\"list_*\"]\n\n[[connections]]\nname = \"work\"\nurl = \"https://a.example\"\ntoken_file = \"/run/token\"\n\n[[connections]]\nname = \"home\"\nurl = \"https://b.example\"\nusername = \"me\"\npassword_command = \"pass show mail\"\n"
        )
        .unwrap();
        let path = file.path().to_str().unwrap();
        let settings = Settings::load(&cli(&["--config", path])).unwrap();
        assert_eq!(settings.connections.len(), 2);
        assert!(!settings.policy.allows(&SPECS[2]));
        assert_eq!(
            settings.connections[1].auth,
            Auth::Basic {
                password: Secret::Command("pass show mail".to_owned()),
                username: "me".to_owned()
            }
        );
    }

    #[test]
    fn duplicate_names_are_rejected() {
        let mut file = tempfile::NamedTempFile::new().unwrap();
        writeln!(
            file,
            "[[connections]]\nname = \"default\"\nurl = \"https://a.example\"\ntoken = \"x\"\n"
        )
        .unwrap();
        let path = file.path().to_str().unwrap();
        let error =
            Settings::load(&cli(&["--config", path, "--url", "u", "--token", "t"])).unwrap_err();
        assert!(error.to_string().contains("two connections"));
    }

    #[test]
    fn no_connection_is_an_error() {
        let mut file = tempfile::NamedTempFile::new().unwrap();
        writeln!(file).unwrap();
        let path = file.path().to_str().unwrap();
        Settings::load(&cli(&["--config", path])).unwrap_err();
    }

    #[test]
    fn http_needs_every_setting() {
        let base = ["--url", "https://jmap.example.com", "--token", "t"];
        let half = [&base[..], &["--http-listen", "127.0.0.1:8080"]].concat();
        Settings::load(&cli(&half)).unwrap_err();
        let full = [
            half.as_slice(),
            &[
                "--http-resource",
                "https://mcp.example.com/mcp/",
                "--http-authorization-server",
                "https://auth.example.com",
                "--http-allowed-clients",
                "https://claude.ai/oauth/client",
                "--http-allowed-users",
                "ada",
            ],
        ]
        .concat();
        let settings = Settings::load(&cli(&full)).unwrap();
        assert_eq!(
            settings.http.map(|http| http.resource),
            Some("https://mcp.example.com/mcp".to_owned())
        );
        assert!(Settings::load(&cli(&base)).unwrap().http.is_none());
    }
}
