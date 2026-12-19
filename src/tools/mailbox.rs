//! Tools for mailboxes (folders and labels).

use crate::{
    account::{self, Target},
    capability::Capability,
    error,
    server::JmapServer,
    tools::AccountArgs,
};
use alloc::collections::BTreeMap;
use jmap_client::{
    core::set::SetObject as _,
    mailbox::{Mailbox, MailboxRights, Property, Role},
};
use rmcp::{
    ErrorData,
    handler::server::wrapper::{Json, Parameters},
    tool, tool_router,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// A mailbox as tools report it.
#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MailboxInfo {
    /// Mailbox ID.
    pub id: String,
    /// Whether the user subscribes to the mailbox.
    pub is_subscribed: bool,
    /// Mailbox name.
    pub name: String,
    /// ID of the parent mailbox, if any.
    pub parent_id: Option<String>,
    /// Names from the top-level mailbox down to this one, joined by `/`.
    pub path: String,
    /// Rights the user has on the mailbox, such as `mayAddItems` or `mayDelete`.
    pub rights: Vec<&'static str>,
    /// Special-use role, such as `inbox`, `sent` or `trash`.
    pub role: Option<String>,
    /// Number of messages in the mailbox.
    pub total_emails: usize,
    /// Number of unread messages in the mailbox.
    pub unread_emails: usize,
}

/// Arguments of `create_mailbox`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateMailboxArgs {
    /// Account selector from `list_accounts`. Omit it to use the primary account.
    pub account: Option<String>,
    /// Name of the new mailbox.
    pub name: String,
    /// ID of the parent mailbox. Omit it to create a top-level mailbox.
    pub parent_id: Option<String>,
}

/// Arguments of `delete_mailbox`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeleteMailboxArgs {
    /// Account selector from `list_accounts`. Omit it to use the primary account.
    pub account: Option<String>,
    /// ID of the mailbox to delete.
    pub id: String,
    /// Also delete messages that are only in this mailbox. Without it, a mailbox that holds messages is not deleted.
    #[serde(default)]
    pub remove_emails: bool,
}

/// Result of a tool that changes one mailbox.
#[derive(Debug, Serialize, JsonSchema)]
pub struct MailboxChanged {
    /// ID of the mailbox.
    pub id: String,
}

/// Arguments of `update_mailbox`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateMailboxArgs {
    /// Account selector from `list_accounts`. Omit it to use the primary account.
    pub account: Option<String>,
    /// ID of the mailbox to change.
    pub id: String,
    /// Subscribe to or unsubscribe from the mailbox.
    pub is_subscribed: Option<bool>,
    /// Move the mailbox to the top level.
    #[serde(default)]
    pub move_to_top_level: bool,
    /// New name of the mailbox.
    pub name: Option<String>,
    /// ID of the new parent mailbox.
    pub parent_id: Option<String>,
    /// New sort order. Lower numbers sort first.
    pub sort_order: Option<u32>,
}

/// Result of `list_mailboxes`.
#[derive(Debug, Serialize, JsonSchema)]
pub struct MailboxList {
    /// Every mailbox of the account, sorted by path.
    pub mailboxes: Vec<MailboxInfo>,
}

#[tool_router(router = mailbox_router, vis = "pub")]
impl JmapServer {
    /// Lists the mailboxes (folders) of a mail account with their roles, paths, message counts and rights.
    #[tool(annotations(read_only_hint = true, open_world_hint = false))]
    async fn list_mailboxes(
        &self,
        Parameters(args): Parameters<AccountArgs>,
    ) -> Result<Json<MailboxList>, ErrorData> {
        let target = account::resolve(
            self.connections(),
            args.account.as_deref(),
            Capability::Mail,
        )?;
        let mut request = target
            .connection
            .client
            .build()
            .account_id(&target.account_id);
        request.get_mailbox();
        let mut response = request
            .send_get_mailbox()
            .await
            .map_err(|failure| error::jmap(&failure))?;
        Ok(Json(MailboxList {
            mailboxes: describe(&response.take_list()),
        }))
    }

    /// Creates a mailbox (folder), optionally inside a parent mailbox.
    #[tool(annotations(
        read_only_hint = false,
        destructive_hint = false,
        idempotent_hint = false,
        open_world_hint = false
    ))]
    async fn create_mailbox(
        &self,
        Parameters(args): Parameters<CreateMailboxArgs>,
    ) -> Result<Json<MailboxChanged>, ErrorData> {
        let target = account::resolve(
            self.connections(),
            args.account.as_deref(),
            Capability::Mail,
        )?;
        let mut request = target
            .connection
            .client
            .build()
            .account_id(&target.account_id);
        let create_id = request
            .set_mailbox()
            .create()
            .name(args.name)
            .parent_id(args.parent_id)
            .create_id()
            .ok_or_else(|| error::invalid("the client produced no creation ID"))?;
        let mut response = request
            .send_set_mailbox()
            .await
            .map_err(|failure| error::jmap(&failure))?;
        let created = response
            .created(&create_id)
            .map_err(|failure| error::jmap(&failure))?;
        Ok(Json(MailboxChanged {
            id: created.id().unwrap_or_default().to_owned(),
        }))
    }

    /// Deletes a mailbox. The server refuses to delete a mailbox that has child mailboxes.
    #[tool(annotations(
        read_only_hint = false,
        destructive_hint = true,
        idempotent_hint = true,
        open_world_hint = false
    ))]
    async fn delete_mailbox(
        &self,
        Parameters(args): Parameters<DeleteMailboxArgs>,
    ) -> Result<Json<MailboxChanged>, ErrorData> {
        let target = account::resolve(
            self.connections(),
            args.account.as_deref(),
            Capability::Mail,
        )?;
        let mut request = target
            .connection
            .client
            .build()
            .account_id(&target.account_id);
        request
            .set_mailbox()
            .destroy([args.id.as_str()])
            .arguments()
            .on_destroy_remove_emails(args.remove_emails);
        let mut response = request
            .send_set_mailbox()
            .await
            .map_err(|failure| error::jmap(&failure))?;
        response
            .destroyed(&args.id)
            .map_err(|failure| error::jmap(&failure))?;
        Ok(Json(MailboxChanged { id: args.id }))
    }

    /// Renames, moves, subscribes or reorders a mailbox. Only the given fields change.
    #[tool(annotations(
        read_only_hint = false,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = false
    ))]
    async fn update_mailbox(
        &self,
        Parameters(args): Parameters<UpdateMailboxArgs>,
    ) -> Result<Json<MailboxChanged>, ErrorData> {
        if args.move_to_top_level && args.parent_id.is_some() {
            return Err(error::invalid(
                "give parent_id or move_to_top_level, not both",
            ));
        }
        let target = account::resolve(
            self.connections(),
            args.account.as_deref(),
            Capability::Mail,
        )?;
        let mut request = target
            .connection
            .client
            .build()
            .account_id(&target.account_id);
        let update = request.set_mailbox().update(&args.id);
        if let Some(name) = args.name {
            update.name(name);
        }
        match (args.parent_id, args.move_to_top_level) {
            (Some(parent), _) => {
                update.parent_id(Some(parent));
            }
            (None, true) => {
                update.parent_id(None::<String>);
            }
            (None, false) => {}
        }
        if let Some(subscribed) = args.is_subscribed {
            update.is_subscribed(subscribed);
        }
        if let Some(order) = args.sort_order {
            update.sort_order(order);
        }
        let mut response = request
            .send_set_mailbox()
            .await
            .map_err(|failure| error::jmap(&failure))?;
        response
            .updated(&args.id)
            .map_err(|failure| error::jmap(&failure))?;
        Ok(Json(MailboxChanged { id: args.id }))
    }
}

/// Returns the ID of the mailbox with a role, such as `inbox` or `trash`.
///
/// # Errors
///
/// Fails if the request fails or no mailbox has the role.
pub async fn id_for_role(target: &Target<'_>, role: &str) -> Result<String, ErrorData> {
    let mut request = target
        .connection
        .client
        .build()
        .account_id(&target.account_id);
    request
        .get_mailbox()
        .properties([Property::Id, Property::Role]);
    let mut response = request
        .send_get_mailbox()
        .await
        .map_err(|failure| error::jmap(&failure))?;
    response
        .take_list()
        .iter()
        .find(|mailbox| {
            role_name(&mailbox.role()).is_some_and(|name| name.eq_ignore_ascii_case(role))
        })
        .and_then(|mailbox| mailbox.id().map(str::to_owned))
        .ok_or_else(|| error::invalid(format!("no mailbox has the role {role}")))
}

/// Returns the mailbox ID given directly or by role, or nothing if neither is given.
///
/// # Errors
///
/// Fails if both are given, or if the role lookup fails.
pub async fn resolve(
    target: &Target<'_>,
    id: Option<String>,
    role: Option<&str>,
) -> Result<Option<String>, ErrorData> {
    match (id, role) {
        (Some(_), Some(_)) => Err(error::invalid("give mailbox_id or mailbox_role, not both")),
        (Some(given), None) => Ok(Some(given)),
        (None, Some(name)) => id_for_role(target, name).await.map(Some),
        (None, None) => Ok(None),
    }
}

/// Converts mailboxes to their reported form and sorts them by path.
fn describe(mailboxes: &[Mailbox]) -> Vec<MailboxInfo> {
    let parents: BTreeMap<String, (String, Option<String>)> = mailboxes
        .iter()
        .filter_map(|mailbox| {
            let id = mailbox.id()?.to_owned();
            Some((
                id,
                (
                    mailbox.name().unwrap_or_default().to_owned(),
                    mailbox.parent_id().map(str::to_owned),
                ),
            ))
        })
        .collect();
    let mut described: Vec<MailboxInfo> = mailboxes
        .iter()
        .map(|mailbox| {
            let id = mailbox.id().unwrap_or_default().to_owned();
            MailboxInfo {
                is_subscribed: mailbox.is_subscribed(),
                name: mailbox.name().unwrap_or_default().to_owned(),
                parent_id: mailbox.parent_id().map(str::to_owned),
                path: path(&parents, &id),
                rights: mailbox.my_rights().map(rights).unwrap_or_default(),
                role: role_name(&mailbox.role()),
                total_emails: mailbox.total_emails(),
                unread_emails: mailbox.unread_emails(),
                id,
            }
        })
        .collect();
    described.sort_by(|left, right| left.path.cmp(&right.path));
    described
}

/// Returns the names of the rights that are granted.
fn rights(granted: &MailboxRights) -> Vec<&'static str> {
    [
        ("mayReadItems", granted.may_read_items()),
        ("mayAddItems", granted.may_add_items()),
        ("mayRemoveItems", granted.may_remove_items()),
        ("maySetSeen", granted.may_set_seen()),
        ("maySetKeywords", granted.may_set_keywords()),
        ("mayCreateChild", granted.may_create_child()),
        ("mayRename", granted.may_rename()),
        ("mayDelete", granted.may_delete()),
        ("maySubmit", granted.may_submit()),
    ]
    .into_iter()
    .filter_map(|(name, allowed)| allowed.then_some(name))
    .collect()
}

/// Builds the `/`-joined path of a mailbox, stopping at cycles.
fn path(parents: &BTreeMap<String, (String, Option<String>)>, id: &str) -> String {
    let mut names = Vec::new();
    let mut current = Some(id.to_owned());
    while let Some(next) = current.take() {
        if names.len() > parents.len() {
            break;
        }
        let Some((name, parent)) = parents.get(&next) else {
            break;
        };
        names.push(name.clone());
        current.clone_from(parent);
    }
    names.reverse();
    names.join("/")
}

/// Returns the RFC 8621 role name, or nothing for a mailbox without a role.
fn role_name(role: &Role) -> Option<String> {
    match role {
        Role::None => None,
        Role::Archive => Some("archive".to_owned()),
        Role::Drafts => Some("drafts".to_owned()),
        Role::Important => Some("important".to_owned()),
        Role::Inbox => Some("inbox".to_owned()),
        Role::Junk => Some("junk".to_owned()),
        Role::Sent => Some("sent".to_owned()),
        Role::Trash => Some("trash".to_owned()),
        Role::Other(name) => Some(name.clone()),
    }
}

#[cfg(test)]
mod tests {
    use super::path;
    use alloc::collections::BTreeMap;

    #[test]
    fn nested_path_is_joined() {
        let parents = BTreeMap::from([
            ("a".to_owned(), ("Work".to_owned(), None)),
            (
                "b".to_owned(),
                ("Projects".to_owned(), Some("a".to_owned())),
            ),
        ]);
        assert_eq!(path(&parents, "b"), "Work/Projects");
    }

    #[test]
    fn cycle_terminates() {
        let parents = BTreeMap::from([
            ("a".to_owned(), ("A".to_owned(), Some("b".to_owned()))),
            ("b".to_owned(), ("B".to_owned(), Some("a".to_owned()))),
        ]);
        assert!(path(&parents, "a").contains('A'));
    }
}
