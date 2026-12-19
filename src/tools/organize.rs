//! Tools that flag, label, move and delete messages.

use crate::{
    account::{self, Target},
    capability::Capability,
    error,
    server::JmapServer,
    tools::mailbox,
};
use alloc::collections::BTreeMap;
use jmap_client::{core::response::EmailSetResponse, email::Email};
use rmcp::{
    ErrorData,
    handler::server::wrapper::{Json, Parameters},
    tool, tool_router,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Result of a tool that changes several messages.
#[derive(Debug, Serialize, JsonSchema)]
pub struct BatchResult {
    /// IDs of the messages that changed.
    pub changed: Vec<String>,
    /// Messages that did not change, with the reason the server gave.
    pub failed: BTreeMap<String, String>,
}

/// Arguments of `delete_emails`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeleteEmailsArgs {
    /// Account selector from `list_accounts`. Omit it to use the primary account.
    pub account: Option<String>,
    /// IDs of the messages to delete.
    pub ids: Vec<String>,
}

/// Arguments of `move_emails`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MoveEmailsArgs {
    /// Account selector from `list_accounts`. Omit it to use the primary account.
    pub account: Option<String>,
    /// IDs of the messages to move.
    pub ids: Vec<String>,
    /// ID of the target mailbox.
    pub mailbox_id: Option<String>,
    /// Role of the target mailbox, such as `archive`, `junk` or `trash`.
    pub mailbox_role: Option<String>,
}

/// Arguments of `update_emails`.
#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateEmailsArgs {
    /// Account selector from `list_accounts`. Omit it to use the primary account.
    pub account: Option<String>,
    /// Keywords to set, such as `$seen`, `$flagged`, `$answered` or a label.
    #[serde(default)]
    pub add_keywords: Vec<String>,
    /// IDs of mailboxes to add the messages to, keeping their other mailboxes.
    #[serde(default)]
    pub add_mailbox_ids: Vec<String>,
    /// IDs of the messages to change.
    pub ids: Vec<String>,
    /// Keywords to clear.
    #[serde(default)]
    pub remove_keywords: Vec<String>,
    /// IDs of mailboxes to take the messages out of. A message must stay in at least one mailbox.
    #[serde(default)]
    pub remove_mailbox_ids: Vec<String>,
}

#[tool_router(router = organize_router, vis = "pub")]
impl JmapServer {
    /// Deletes messages for good. To keep a way back, move them to the trash with `move_emails` instead.
    #[tool(annotations(
        read_only_hint = false,
        destructive_hint = true,
        idempotent_hint = true,
        open_world_hint = false
    ))]
    async fn delete_emails(
        &self,
        Parameters(args): Parameters<DeleteEmailsArgs>,
    ) -> Result<Json<BatchResult>, ErrorData> {
        require_ids(&args.ids)?;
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
            .set_email()
            .destroy(args.ids.iter().map(String::as_str));
        let response = request
            .send_set_email()
            .await
            .map_err(|failure| error::jmap(&failure))?;
        Ok(Json(batch(response, &args.ids, |set, id| {
            set.destroyed(id)
        })))
    }

    /// Moves messages to one mailbox, taking them out of every other mailbox.
    /// Use `mailbox_role: "trash"` to move them to the trash.
    #[tool(annotations(
        read_only_hint = false,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = false
    ))]
    async fn move_emails(
        &self,
        Parameters(args): Parameters<MoveEmailsArgs>,
    ) -> Result<Json<BatchResult>, ErrorData> {
        require_ids(&args.ids)?;
        let target = account::resolve(
            self.connections(),
            args.account.as_deref(),
            Capability::Mail,
        )?;
        let mailbox_id = mailbox::resolve(&target, args.mailbox_id, args.mailbox_role.as_deref())
            .await?
            .ok_or_else(|| error::invalid("give mailbox_id or mailbox_role"))?;
        update(&target, &args.ids, |email| {
            email.mailbox_ids([mailbox_id.as_str()]);
        })
        .await
    }

    /// Sets or clears keywords and adds or removes mailboxes on messages.
    /// Keywords include `$seen` (read), `$flagged` (starred), `$answered` and labels.
    #[tool(annotations(
        read_only_hint = false,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = false
    ))]
    async fn update_emails(
        &self,
        Parameters(args): Parameters<UpdateEmailsArgs>,
    ) -> Result<Json<BatchResult>, ErrorData> {
        require_ids(&args.ids)?;
        if args.add_keywords.is_empty()
            && args.remove_keywords.is_empty()
            && args.add_mailbox_ids.is_empty()
            && args.remove_mailbox_ids.is_empty()
        {
            return Err(error::invalid("give at least one change"));
        }
        let target = account::resolve(
            self.connections(),
            args.account.as_deref(),
            Capability::Mail,
        )?;
        update(&target, &args.ids, |email| {
            for keyword in &args.add_keywords {
                email.keyword(keyword, true);
            }
            for keyword in &args.remove_keywords {
                email.keyword(keyword, false);
            }
            for mailbox_id in &args.add_mailbox_ids {
                email.mailbox_id(mailbox_id, true);
            }
            for mailbox_id in &args.remove_mailbox_ids {
                email.mailbox_id(mailbox_id, false);
            }
        })
        .await
    }
}

/// Sorts the messages of a set response into changed and failed.
fn batch<F>(mut response: EmailSetResponse, ids: &[String], mut outcome: F) -> BatchResult
where
    F: FnMut(&mut EmailSetResponse, &str) -> jmap_client::Result<()>,
{
    let mut result = BatchResult {
        changed: Vec::new(),
        failed: BTreeMap::new(),
    };
    for id in ids {
        match outcome(&mut response, id) {
            Ok(()) => result.changed.push(id.clone()),
            Err(failure) => {
                result.failed.insert(id.clone(), failure.to_string());
            }
        }
    }
    result
}

/// Rejects an empty list of message IDs.
fn require_ids(ids: &[String]) -> Result<(), ErrorData> {
    if ids.is_empty() {
        Err(error::invalid("give at least one message ID"))
    } else {
        Ok(())
    }
}

/// Applies the same patch to every message.
async fn update<F>(
    target: &Target<'_>,
    ids: &[String],
    patch: F,
) -> Result<Json<BatchResult>, ErrorData>
where
    F: Fn(&mut Email<jmap_client::Set>),
{
    let mut request = target
        .connection
        .client
        .build()
        .account_id(&target.account_id);
    let email_set = request.set_email();
    for id in ids {
        patch(email_set.update(id));
    }
    let response = request
        .send_set_email()
        .await
        .map_err(|failure| error::jmap(&failure))?;
    Ok(Json(batch(response, ids, |set, id| {
        set.updated(id).map(|_| ())
    })))
}
