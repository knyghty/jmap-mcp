//! Tools that send messages, each after the user approves it.

use crate::{
    account::{self, Target},
    capability::Capability,
    confirm::Approval,
    error,
    mail::{self, Address},
    server::JmapServer,
    tools::{compose, mailbox},
};
use jmap_client::{
    core::set::SetObject as _,
    email::{Email, Property},
    identity::Identity,
};
use rmcp::{
    ErrorData, RoleServer,
    handler::server::wrapper::{Json, Parameters},
    service::{ElicitationError, ElicitationMode, RequestContext},
    tool, tool_router,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// What the recipient will see, shown to the user before a send.
#[derive(Debug, Serialize, JsonSchema)]
pub struct Preview {
    /// File names of the attachments.
    pub attachments: Vec<String>,
    /// Blind carbon-copy recipients.
    pub bcc: Vec<Address>,
    /// Carbon-copy recipients.
    pub cc: Vec<Address>,
    /// The start of the body.
    pub excerpt: Option<String>,
    /// The sending identity's address.
    pub from: String,
    /// Subject.
    pub subject: Option<String>,
    /// Primary recipients.
    pub to: Vec<Address>,
}

/// The user's answer to a send prompt.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct SendApproval {
    /// Send the message.
    pub send: bool,
}

rmcp::elicit_safe!(SendApproval);

/// Arguments of `send_draft`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SendDraftArgs {
    /// Account selector from `list_accounts`. Omit it to use the primary account.
    pub account: Option<String>,
    /// Token from an earlier call that returned `status: "confirm"`, after the user approved the preview.
    pub confirmation_token: Option<String>,
    /// Message ID of the draft.
    pub id: String,
    /// Identity ID from `list_identities`. Omit it to use the identity that matches the draft's `From`.
    pub identity_id: Option<String>,
}

/// Result of a send tool.
#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SendOutcome {
    /// Token to pass back, only with `status: "confirm"`.
    pub confirmation_token: Option<String>,
    /// What the message looks like.
    pub preview: Preview,
    /// `sent`; `confirm` when the user must approve the preview first; or `declined`.
    pub status: &'static str,
    /// `EmailSubmission` ID, once sent.
    pub submission_id: Option<String>,
}

#[tool_router(router = send_router, vis = "pub")]
impl JmapServer {
    /// Sends a draft. The user approves the recipients, subject and attachments first.
    /// When the client cannot ask the user, the first call returns a preview and a token.
    /// Show the preview to the user, and call again with the token only after they approve it.
    #[tool(annotations(
        read_only_hint = false,
        destructive_hint = false,
        idempotent_hint = false,
        open_world_hint = true
    ))]
    async fn send_draft(
        &self,
        context: RequestContext<RoleServer>,
        Parameters(args): Parameters<SendDraftArgs>,
    ) -> Result<Json<SendOutcome>, ErrorData> {
        let target = account::resolve(
            self.connections(),
            args.account.as_deref(),
            Capability::Submission,
        )?;
        let draft = fetch_draft(&target, &args.id).await?;
        let identities = compose::identities(&target, None).await?;
        let identity = choose_identity(&identities, &draft, args.identity_id.as_deref())
            .ok_or_else(|| error::invalid("no identity matches; call list_identities"))?;
        let preview = Preview {
            attachments: mail::attachments(&draft)
                .into_iter()
                .map(|file| file.name.unwrap_or_else(|| "(unnamed)".to_owned()))
                .collect(),
            bcc: mail::addresses(draft.bcc()),
            cc: mail::addresses(draft.cc()),
            excerpt: draft.preview().map(str::to_owned),
            from: identity.email().unwrap_or_default().to_owned(),
            subject: draft.subject().map(str::to_owned),
            to: mail::addresses(draft.to()),
        };
        let approval = Approval {
            account_id: target.account_id.clone(),
            connection: target.connection.name.clone(),
            email_id: args.id.clone(),
            identity_id: identity.id().unwrap_or_default().to_owned(),
        };
        if self.confirm_sends() {
            let can_ask = context
                .protocol_version()
                .is_none_or(|version| version.has_initialize())
                && context
                    .peer
                    .supported_elicitation_modes()
                    .contains(&ElicitationMode::Form);
            if can_ask {
                let approved = match context.peer.elicit::<SendApproval>(prompt(&preview)).await {
                    Ok(answer) => answer.is_some_and(|given| given.send),
                    Err(ElicitationError::Service(failure)) => {
                        return Err(error::invalid(format!(
                            "could not ask the user to approve the send: {failure}"
                        )));
                    }
                    Err(_) => false,
                };
                if !approved {
                    return Ok(Json(outcome("declined", preview, None, None)));
                }
            } else if let Some(token) = args.confirmation_token.as_deref() {
                if !self.confirmations().redeem(token, &approval) {
                    return Err(error::invalid(
                        "the confirmation token is unknown, used, expired or for another message",
                    ));
                }
            } else {
                let token = self.confirmations().issue(approval);
                return Ok(Json(outcome("confirm", preview, Some(token), None)));
            }
        }
        let submission_id = submit(&target, &args.id, &approval.identity_id).await?;
        Ok(Json(outcome("sent", preview, None, Some(submission_id))))
    }
}

/// Picks the identity with the given ID, or the one that matches the draft's `From`, or the first.
fn choose_identity<'list>(
    identities: &'list [Identity],
    draft: &Email,
    wanted: Option<&str>,
) -> Option<&'list Identity> {
    let senders = mail::addresses(draft.from());
    wanted.map_or_else(
        || {
            identities
                .iter()
                .find(|found| {
                    senders.iter().any(|sender| {
                        found
                            .email()
                            .is_some_and(|email| email.eq_ignore_ascii_case(&sender.email))
                    })
                })
                .or_else(|| identities.first())
        },
        |id| identities.iter().find(|found| found.id() == Some(id)),
    )
}

/// Fetches a draft and checks that it is one.
async fn fetch_draft(target: &Target<'_>, id: &str) -> Result<Email, ErrorData> {
    let mut request = target
        .connection
        .client
        .build()
        .account_id(&target.account_id);
    request.get_email().ids([id]).properties([
        Property::Id,
        Property::Keywords,
        Property::From,
        Property::To,
        Property::Cc,
        Property::Bcc,
        Property::Subject,
        Property::Preview,
        Property::Attachments,
    ]);
    let mut response = request
        .send_get_email()
        .await
        .map_err(|failure| error::jmap(&failure))?;
    let draft = response
        .take_list()
        .into_iter()
        .next()
        .ok_or_else(|| error::invalid(format!("no message has the ID {id}")))?;
    if !draft.keywords().contains(&"$draft") {
        return Err(error::invalid(format!("message {id} is not a draft")));
    }
    Ok(draft)
}

/// Builds a send result.
const fn outcome(
    status: &'static str,
    preview: Preview,
    confirmation_token: Option<String>,
    submission_id: Option<String>,
) -> SendOutcome {
    SendOutcome {
        confirmation_token,
        preview,
        status,
        submission_id,
    }
}

/// Writes the question that asks the user to approve a send.
fn prompt(preview: &Preview) -> String {
    let list = |addresses: &[Address]| {
        addresses
            .iter()
            .map(|address| address.email.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    };
    format!(
        "Send this message?\nFrom: {}\nTo: {}\nCc: {}\nBcc: {}\nSubject: {}\nAttachments: {}\n\n{}",
        preview.from,
        list(&preview.to),
        list(&preview.cc),
        list(&preview.bcc),
        preview.subject.as_deref().unwrap_or(""),
        preview.attachments.join(", "),
        preview.excerpt.as_deref().unwrap_or(""),
    )
}

/// Submits a draft, then moves it from the drafts mailbox to the sent mailbox.
async fn submit(
    target: &Target<'_>,
    email_id: &str,
    identity_id: &str,
) -> Result<String, ErrorData> {
    let drafts = mailbox::id_for_role(target, "drafts").await.ok();
    let sent = mailbox::id_for_role(target, "sent").await.ok();
    let mut request = target
        .connection
        .client
        .build()
        .account_id(&target.account_id);
    let submissions = request.set_email_submission();
    let create_id = submissions
        .create()
        .email_id(email_id)
        .identity_id(identity_id)
        .create_id()
        .ok_or_else(|| error::invalid("the client produced no creation ID"))?;
    let after = submissions.arguments().on_success_update_email(&create_id);
    after.keyword("$draft", false);
    if let Some(sent_id) = &sent {
        after.mailbox_id(sent_id, true);
        if let Some(drafts_id) = &drafts {
            after.mailbox_id(drafts_id, false);
        }
    }
    let response = request
        .send()
        .await
        .map_err(|failure| error::jmap(&failure))?;
    let mut responses = response.unwrap_method_responses().into_iter();
    let mut created = responses
        .next()
        .ok_or_else(|| error::invalid("the server sent no response"))?
        .unwrap_set_email_submission()
        .map_err(|failure| error::jmap(&failure))?;
    let submission_id = created
        .created(&create_id)
        .map_err(|failure| error::jmap(&failure))?
        .id()
        .unwrap_or_default()
        .to_owned();
    let moved = responses
        .next()
        .ok_or_else(|| error::invalid("the server did not update the draft"))
        .and_then(|update| {
            update
                .unwrap_set_email()
                .and_then(|mut set| set.updated(email_id))
                .map_err(|failure| error::jmap(&failure))
        });
    moved.map_err(|failure| {
        error::invalid(format!(
            "the message was sent as submission {submission_id}, but the draft was not marked \
             as sent, so do not send it again: {}",
            failure.message
        ))
    })?;
    Ok(submission_id)
}

#[cfg(test)]
mod tests {
    use super::{Preview, prompt};
    use crate::mail::Address;

    #[test]
    fn prompt_lists_every_recipient_and_attachment() {
        let preview = Preview {
            attachments: vec!["a.pdf".to_owned()],
            bcc: vec![Address {
                email: "hidden@example.org".to_owned(),
                name: None,
            }],
            cc: Vec::new(),
            excerpt: Some("Hello".to_owned()),
            from: "me@example.org".to_owned(),
            subject: Some("Hi".to_owned()),
            to: vec![Address {
                email: "you@example.org".to_owned(),
                name: None,
            }],
        };
        let text = prompt(&preview);
        for expected in [
            "hidden@example.org",
            "you@example.org",
            "a.pdf",
            "me@example.org",
            "Hi",
        ] {
            assert!(text.contains(expected), "{expected} missing from {text}");
        }
    }
}
