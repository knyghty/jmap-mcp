//! Account discovery and selection across connections.

use crate::{capability::Capability, connection::Connection, error};
use jmap_client::core::request::Request;
use rmcp::ErrorData;
use schemars::JsonSchema;
use serde::Serialize;

/// A JMAP account as tools report it.
#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AccountInfo {
    /// Capability URIs that the account supports.
    pub capabilities: Vec<String>,
    /// Name of the connection that holds the account.
    pub connection: String,
    /// JMAP account ID.
    pub id: String,
    /// Whether this is the user's own account rather than a shared one.
    pub is_personal: bool,
    /// Whether the account is read-only for this user.
    pub is_read_only: bool,
    /// Account name, usually an email address.
    pub name: String,
    /// Capability URIs for which this is the primary account.
    pub primary_for: Vec<String>,
    /// Selector to pass as the `account` argument of other tools.
    pub selector: String,
}

/// The account a tool call operates on.
pub struct Target<'conn> {
    /// JMAP account ID.
    pub account_id: String,
    /// Connection that holds the account.
    pub connection: &'conn Connection,
}

impl<'conn> Target<'conn> {
    /// Starts a request on this account that names only capabilities the session offers.
    ///
    /// The client library names a fixed list, and RFC 8620 lets a server refuse a request
    /// that names a capability it does not offer.
    pub fn request(&self) -> Request<'conn> {
        let session = self.connection.client.session();
        let mut request = self.connection.client.build().account_id(&self.account_id);
        request
            .using
            .retain(|uri| session.has_capability(uri.as_ref()));
        request
    }
}

/// Lists every account of every connection.
pub fn list(connections: &[Connection]) -> Vec<AccountInfo> {
    let mut accounts = Vec::new();
    for connection in connections {
        let session = connection.client.session();
        let mut ids: Vec<&String> = session.accounts().collect();
        ids.sort();
        for id in ids {
            let Some(account) = session.account(id) else {
                continue;
            };
            let mut capabilities: Vec<String> = account.capabilities().cloned().collect();
            capabilities.sort();
            let mut primary_for: Vec<String> = session
                .primary_accounts()
                .filter(|&(_, primary)| primary == id)
                .map(|(capability, _)| capability.clone())
                .collect();
            primary_for.sort();
            accounts.push(AccountInfo {
                capabilities,
                connection: connection.name.clone(),
                id: id.clone(),
                is_personal: account.is_personal(),
                is_read_only: account.is_read_only(),
                name: account.name().to_owned(),
                primary_for,
                selector: format!("{}/{id}", connection.name),
            });
        }
    }
    accounts
}

/// Returns whether any account of any connection supports the capability.
///
/// Every server supports the core capability, which accounts do not list.
pub fn any_supports(connections: &[Connection], capability: Capability) -> bool {
    capability == Capability::Core
        || list(connections).iter().any(|account| {
            account
                .capabilities
                .iter()
                .any(|uri| uri == capability.uri())
        })
}

/// Finds the account that a selector names and checks that it supports the capability.
///
/// A selector is `connection/accountId`, an account ID, an account name or a connection name.
/// Without a selector, the primary account for the capability on the first connection that has one is used.
///
/// # Errors
///
/// Fails if no account matches or the matching account lacks the capability.
pub fn resolve<'conn>(
    connections: &'conn [Connection],
    selector: Option<&str>,
    capability: Capability,
) -> Result<Target<'conn>, ErrorData> {
    let accounts = list(connections);
    let supports = |account: &AccountInfo| {
        account
            .capabilities
            .iter()
            .any(|uri| uri == capability.uri())
    };
    let is_primary = |account: &AccountInfo| {
        account
            .primary_for
            .iter()
            .any(|uri| uri == capability.uri())
    };
    let chosen = selector.map_or_else(
        || {
            accounts
                .iter()
                .find(|account| is_primary(account))
                .or_else(|| accounts.iter().find(|account| supports(account)))
        },
        |wanted| {
            accounts
                .iter()
                .find(|account| account.selector == wanted || account.id == wanted)
                .or_else(|| {
                    accounts
                        .iter()
                        .find(|account| account.name.eq_ignore_ascii_case(wanted))
                })
                .or_else(|| {
                    accounts
                        .iter()
                        .find(|account| account.connection == wanted && is_primary(account))
                })
        },
    );
    let Some(account) = chosen else {
        return Err(error::invalid(format!(
            "no account supports {}{}; call list_accounts to see the accounts",
            capability.uri(),
            selector
                .map(|wanted| format!(" for selector {wanted}"))
                .unwrap_or_default()
        )));
    };
    if !supports(account) {
        return Err(error::invalid(format!(
            "account {} does not support {}",
            account.selector,
            capability.uri()
        )));
    }
    let Some(connection) = connections
        .iter()
        .find(|candidate| candidate.name == account.connection)
    else {
        return Err(error::invalid(format!(
            "connection {} is gone",
            account.connection
        )));
    };
    Ok(Target {
        account_id: account.id.clone(),
        connection,
    })
}
