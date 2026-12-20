//! Tools that send messages, each after the user approves it.

use crate::{
    account::{self, Target},
    capability::Capability,
    confirm::Approval,
    error,
    mail::{self, Address},
    server::JmapServer,
    tools::{
        AccountArgs,
        approve::{self, Decision},
        compose, mailbox, raw,
    },
};
use chrono::{DateTime, SecondsFormat, Utc};
use jmap_client::{
    core::set::SetObject as _,
    email::{Email, Property},
    email_submission::{Address as EnvelopeAddress, UndoStatus, query::Filter},
    identity::Identity,
};
use rmcp::{
    ErrorData, RoleServer,
    handler::server::wrapper::{Json, Parameters},
    service::RequestContext,
    tool, tool_router,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

/// The capabilities that mail methods need.
const MAIL: &[&str] = &["urn:ietf:params:jmap:core", "urn:ietf:params:jmap:mail"];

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
    /// When the server releases the message. `None` means now.
    pub send_at: Option<String>,
    /// Subject.
    pub subject: Option<String>,
    /// Primary recipients.
    pub to: Vec<Address>,
}

/// Result of `cancel_scheduled`.
#[derive(Debug, Serialize, JsonSchema)]
pub struct Cancelled {
    /// Submission ID of the cancelled send.
    pub id: String,
}

/// Arguments of `cancel_scheduled`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CancelScheduledArgs {
    /// Account selector from `list_accounts`. Omit it to use the primary account.
    pub account: Option<String>,
    /// Submission ID from `list_scheduled` or `send_draft`.
    pub id: String,
}

/// A send that the server has not released yet.
#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Scheduled {
    /// Message ID of the message.
    pub email_id: String,
    /// Submission ID, for `cancel_scheduled`.
    pub id: String,
    /// Envelope recipients.
    pub recipients: Vec<String>,
    /// When the server releases the message.
    pub send_at: Option<String>,
}

/// Result of `list_scheduled`.
#[derive(Debug, Serialize, JsonSchema)]
pub struct ScheduledList {
    /// Sends that can still be cancelled.
    pub scheduled: Vec<Scheduled>,
}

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
    /// When to send, in RFC 3339 form such as `2026-03-01T09:00:00Z`. Omit it to send now.
    pub send_at: Option<String>,
}

/// Result of a send tool.
#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SendOutcome {
    /// Token to pass back, only with `status: "confirm"`.
    pub confirmation_token: Option<String>,
    /// What the message looks like.
    pub preview: Preview,
    /// `sent`; `scheduled`; `confirm` when the user must approve the preview first; or `declined`.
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
        let send_at = match args.send_at.as_deref() {
            Some(text) => Some(schedule(&target, text).await?),
            None => None,
        };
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
            send_at: send_at.map(|when| when.to_rfc3339_opts(SecondsFormat::Secs, true)),
            subject: draft.subject().map(str::to_owned),
            to: mail::addresses(draft.to()),
        };
        let identity_id = identity.id().unwrap_or_default().to_owned();
        let approval = Approval {
            account_id: target.account_id.clone(),
            action: format!(
                "send {} as {identity_id} at {:?}",
                args.id,
                send_at.map(|when| when.timestamp())
            ),
            connection: target.connection.name.clone(),
            subject: None,
        };
        let token = args.confirmation_token.as_deref();
        match approve::decide(self, &context, approval, token, prompt(&preview)).await? {
            Decision::Approved => {}
            Decision::Confirm(issued) => {
                return Ok(Json(outcome("confirm", preview, Some(issued), None)));
            }
            Decision::Declined => return Ok(Json(outcome("declined", preview, None, None))),
        }
        let submission_id = submit(&target, &args.id, &identity_id, &preview).await?;
        if let Err(failure) = mark_original(&target, &args.id).await {
            tracing::warn!("sent, but could not mark the original: {}", failure.message);
        }
        let status = if preview.send_at.is_some() {
            "scheduled"
        } else {
            "sent"
        };
        Ok(Json(outcome(status, preview, None, Some(submission_id))))
    }

    /// Lists sends that the server has not released yet and that can still be cancelled.
    #[tool(annotations(
        read_only_hint = true,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = false
    ))]
    async fn list_scheduled(
        &self,
        Parameters(args): Parameters<AccountArgs>,
    ) -> Result<Json<ScheduledList>, ErrorData> {
        let target = account::resolve(
            self.connections(),
            args.account.as_deref(),
            Capability::Submission,
        )?;
        let mut query = target
            .connection
            .client
            .build()
            .account_id(&target.account_id);
        query
            .query_email_submission()
            .filter(Filter::undo_status(UndoStatus::Pending));
        let ids = query
            .send_query_email_submission()
            .await
            .map_err(|failure| error::jmap(&failure))?
            .take_ids();
        if ids.is_empty() {
            return Ok(Json(ScheduledList {
                scheduled: Vec::new(),
            }));
        }
        let mut request = target
            .connection
            .client
            .build()
            .account_id(&target.account_id);
        request.get_email_submission().ids(ids);
        let scheduled = request
            .send_get_email_submission()
            .await
            .map_err(|failure| error::jmap(&failure))?
            .take_list()
            .iter()
            .map(|submission| Scheduled {
                email_id: submission.email_id().unwrap_or_default().to_owned(),
                id: submission.id().unwrap_or_default().to_owned(),
                recipients: submission
                    .rcpt_to()
                    .unwrap_or_default()
                    .iter()
                    .map(|address| address.email().to_owned())
                    .collect(),
                send_at: mail::date(submission.send_at()),
            })
            .collect();
        Ok(Json(ScheduledList { scheduled }))
    }

    /// Cancels a scheduled send and puts the message back in the drafts mailbox.
    #[tool(annotations(
        read_only_hint = false,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = false
    ))]
    async fn cancel_scheduled(
        &self,
        Parameters(args): Parameters<CancelScheduledArgs>,
    ) -> Result<Json<Cancelled>, ErrorData> {
        let target = account::resolve(
            self.connections(),
            args.account.as_deref(),
            Capability::Submission,
        )?;
        let drafts = mailbox::id_for_role(&target, "drafts").await.ok();
        let sent = mailbox::id_for_role(&target, "sent").await.ok();
        let mut request = target
            .connection
            .client
            .build()
            .account_id(&target.account_id);
        let submissions = request.set_email_submission();
        submissions
            .update(&args.id)
            .undo_status(UndoStatus::Canceled);
        let restore = submissions.arguments().on_success_update_email_id(&args.id);
        restore.keyword("$draft", true);
        if let Some(drafts_id) = &drafts {
            restore.mailbox_id(drafts_id, true);
            if let Some(sent_id) = &sent {
                restore.mailbox_id(sent_id, false);
            }
        }
        let response = request
            .send()
            .await
            .map_err(|failure| error::jmap(&failure))?;
        let mut responses = response.unwrap_method_responses().into_iter();
        responses
            .next()
            .ok_or_else(|| error::invalid("the server sent no response"))?
            .unwrap_set_email_submission()
            .and_then(|mut set| set.updated(&args.id))
            .map_err(|failure| error::jmap(&failure))?;
        let restored = responses
            .next()
            .ok_or_else(|| error::invalid("the server did not update the message"))
            .and_then(|update| {
                update
                    .unwrap_set_email()
                    .map_err(|failure| error::jmap(&failure))
            });
        restored.map_err(|failure| {
            error::invalid(format!(
                "the send was cancelled, but the message was not moved back to drafts: {}",
                failure.message
            ))
        })?;
        Ok(Json(Cancelled { id: args.id }))
    }
}

/// Parses a `send_at` time and checks that the account can schedule that far ahead.
async fn schedule(target: &Target<'_>, text: &str) -> Result<DateTime<Utc>, ErrorData> {
    let when = DateTime::parse_from_rfc3339(text)
        .map_err(|failure| error::invalid(format!("send_at is not an RFC 3339 time: {failure}")))?
        .with_timezone(&Utc);
    let limit = target
        .connection
        .account_capability(
            &target.account_id,
            Capability::Submission.uri(),
            "maxDelayedSend",
        )
        .await
        .map_err(|failure| error::invalid(format!("{failure:#}")))?
        .and_then(|value| value.as_u64())
        .unwrap_or(0);
    if limit == 0 {
        return Err(error::invalid("this account cannot schedule sends"));
    }
    let delay = when.signed_duration_since(Utc::now()).num_seconds();
    if delay <= 0 {
        return Err(error::invalid("send_at is in the past"));
    }
    if delay.unsigned_abs() > limit {
        return Err(error::invalid(format!(
            "the server schedules sends at most {limit} seconds ahead"
        )));
    }
    Ok(when)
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
        "Send this message?\nWhen: {}\nFrom: {}\nTo: {}\nCc: {}\nBcc: {}\nSubject: {}\nAttachments: {}\n\n{}",
        preview.send_at.as_deref().unwrap_or("now"),
        preview.from,
        list(&preview.to),
        list(&preview.cc),
        list(&preview.bcc),
        preview.subject.as_deref().unwrap_or(""),
        preview.attachments.join(", "),
        preview.excerpt.as_deref().unwrap_or(""),
    )
}

/// Marks the message that a sent reply or forward came from, as RFC 8621 section 2.1 asks.
///
/// A reply names the original in `In-Reply-To` and marks it `$answered`. A forward names it
/// only as the last `References` entry and marks it `$forwarded`. Find the original with the
/// `header` filter first, then among the draft's thread, for servers that do not index headers.
///
/// # Errors
///
/// Fails if a JMAP call fails or the server refuses the update.
async fn mark_original(target: &Target<'_>, draft_id: &str) -> Result<(), ErrorData> {
    let draft = raw::call(
        target,
        MAIL,
        "Email/get",
        raw::fields([
            ("ids", Some(json!([draft_id]))),
            (
                "properties",
                Some(json!(["inReplyTo", "references", "threadId"])),
            ),
        ]),
    )
    .await?;
    let found = |pointer: &str| draft.pointer(pointer).cloned().unwrap_or_default();
    let ids = |value: &Value| value.as_array().cloned().unwrap_or_default();
    let in_reply_to = ids(&found("/list/0/inReplyTo"));
    let references = ids(&found("/list/0/references"));
    let (keyword, message_id) = match (in_reply_to.first(), references.last()) {
        (Some(id), _) => ("$answered", id.clone()),
        (None, Some(id)) => ("$forwarded", id.clone()),
        (None, None) => return Ok(()),
    };
    let other = |id: &&str| *id != draft_id;
    let query = raw::call(
        target,
        MAIL,
        "Email/query",
        raw::fields([(
            "filter",
            Some(json!({"header": ["Message-ID", format!("<{}>", message_id.as_str().unwrap_or_default())]})),
        )]),
    )
    .await?;
    let mut originals: Vec<String> = ids(&query.get("ids").cloned().unwrap_or_default())
        .iter()
        .filter_map(Value::as_str)
        .filter(other)
        .map(str::to_owned)
        .collect();
    if originals.is_empty() {
        originals = in_thread(target, &found("/list/0/threadId"), &message_id).await?;
        originals.retain(|id| other(&id.as_str()));
    }
    if originals.is_empty() {
        tracing::warn!("sent, but found no original with Message-ID {message_id}");
        return Ok(());
    }
    let update: Map<String, Value> = originals
        .iter()
        .map(|id| (id.clone(), json!({format!("keywords/{keyword}"): true})))
        .collect();
    let response = raw::call(
        target,
        MAIL,
        "Email/set",
        raw::fields([("update", Some(Value::Object(update)))]),
    )
    .await?;
    originals
        .iter()
        .try_for_each(|id| raw::updated(&response, id))
}

/// Returns the members of a thread whose `Message-ID` is `message_id`.
///
/// # Errors
///
/// Fails if a JMAP call fails.
async fn in_thread(
    target: &Target<'_>,
    thread_id: &Value,
    message_id: &Value,
) -> Result<Vec<String>, ErrorData> {
    let thread = raw::call(
        target,
        MAIL,
        "Thread/get",
        raw::fields([("ids", Some(json!([thread_id])))]),
    )
    .await?;
    let members = raw::call(
        target,
        MAIL,
        "Email/get",
        raw::fields([
            ("ids", thread.pointer("/list/0/emailIds").cloned()),
            ("properties", Some(json!(["messageId"]))),
        ]),
    )
    .await?;
    Ok(members
        .get("list")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|email| {
            email
                .get("messageId")
                .and_then(Value::as_array)
                .is_some_and(|own| own.contains(message_id))
        })
        .filter_map(|email| email.get("id").and_then(Value::as_str))
        .map(str::to_owned)
        .collect())
}

/// Submits a draft, then moves it from the drafts mailbox to the sent mailbox.
async fn submit(
    target: &Target<'_>,
    email_id: &str,
    identity_id: &str,
    preview: &Preview,
) -> Result<String, ErrorData> {
    let drafts = mailbox::id_for_role(target, "drafts").await.ok();
    let sent = mailbox::id_for_role(target, "sent").await.ok();
    let mut request = target
        .connection
        .client
        .build()
        .account_id(&target.account_id);
    let submissions = request.set_email_submission();
    let submission = submissions
        .create()
        .email_id(email_id)
        .identity_id(identity_id);
    if let Some(when) = &preview.send_at {
        submission.envelope(
            EnvelopeAddress::new(preview.from.clone()).parameter("HOLDUNTIL", Some(when.clone())),
            preview
                .to
                .iter()
                .chain(&preview.cc)
                .chain(&preview.bcc)
                .map(|address| address.email.clone()),
        );
    }
    let create_id = submission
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
            send_at: Some("2026-03-01T09:00:00Z".to_owned()),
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
            "2026-03-01T09:00:00Z",
        ] {
            assert!(text.contains(expected), "{expected} missing from {text}");
        }
    }
}
