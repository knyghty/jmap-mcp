//! Tools that write drafts and upload attachments, and list sending identities.

use crate::{
    account::{self, Target},
    capability::Capability,
    error,
    mail::{self, Address},
    quote::{self, Original},
    server::JmapServer,
    tools::{AccountArgs, mailbox},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use jmap_client::{
    core::set::SetObject as _,
    email::{EmailBodyPart, Property as EmailProperty},
    identity::{Identity, Property},
};
use rmcp::{
    ErrorData,
    handler::server::wrapper::{Json, Parameters},
    tool, tool_router,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Largest original body that a reply or forward quotes, in bytes.
const MAX_QUOTED_BYTES: usize = 100_000;

/// Arguments of `create_draft`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateDraftArgs {
    /// Account selector from `list_accounts`. Omit it to use the primary account.
    pub account: Option<String>,
    /// Files to attach: uploads from `upload_attachment`, or attachments of other messages.
    #[serde(default)]
    pub attachments: Vec<DraftAttachment>,
    /// Blind carbon-copy recipients.
    #[serde(default)]
    pub bcc: Vec<Address>,
    /// Plain-text body.
    pub body: Option<String>,
    /// Carbon-copy recipients. For a reply-all, omit it to copy the original's other recipients.
    #[serde(default)]
    pub cc: Vec<Address>,
    /// Message ID to forward. Its text is included below `body` and its attachments are attached.
    pub forward_id: Option<String>,
    /// HTML body. With `body` too, the message carries both.
    pub html_body: Option<String>,
    /// Identity ID from `list_identities` to send as. Omit it to use the first identity.
    pub identity_id: Option<String>,
    /// Message ID to reply to. Its text is quoted below `body`, and the threading headers are set.
    pub in_reply_to_id: Option<String>,
    /// With `in_reply_to_id`, also copy everyone the original was sent to.
    #[serde(default)]
    pub reply_all: bool,
    /// Subject. For a reply or forward, omit it to use the original's with `Re:` or `Fwd:`.
    pub subject: Option<String>,
    /// Primary recipients. For a reply, omit them to answer the sender.
    #[serde(default)]
    pub to: Vec<Address>,
}

/// An attachment of a draft.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DraftAttachment {
    /// Blob ID from `upload_attachment` or from the `attachments` of `get_email`.
    pub blob_id: String,
    /// Media type, such as `application/pdf`.
    #[serde(rename = "type")]
    pub media_type: String,
    /// File name.
    pub name: String,
}

/// Result of `create_draft`.
#[derive(Debug, Serialize, JsonSchema)]
pub struct DraftCreated {
    /// Message ID of the draft.
    pub id: String,
}

/// A sending identity.
#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct IdentityInfo {
    /// Addresses that get a blind copy of every message sent with this identity.
    pub bcc: Vec<Address>,
    /// The `From` address.
    pub email: String,
    /// Identity ID.
    pub id: String,
    /// Whether the user may delete the identity.
    pub may_delete: bool,
    /// The `From` display name.
    pub name: String,
    /// Default `Reply-To` addresses.
    pub reply_to: Vec<Address>,
    /// Plain-text signature.
    pub text_signature: Option<String>,
}

/// Result of `list_identities`.
#[derive(Debug, Serialize, JsonSchema)]
pub struct IdentityList {
    /// Every identity of the account.
    pub identities: Vec<IdentityInfo>,
}

/// Result of `upload_attachment`.
#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Uploaded {
    /// Blob ID to pass to `create_draft`.
    pub blob_id: String,
    /// Media type the server recorded.
    #[serde(rename = "type")]
    pub media_type: String,
    /// Size in bytes.
    pub size: usize,
}

/// Arguments of `upload_attachment`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UploadAttachmentArgs {
    /// Account selector from `list_accounts`. Omit it to use the primary account.
    pub account: Option<String>,
    /// File content, base64-encoded.
    pub content_base64: String,
    /// Media type, such as `application/pdf`.
    #[serde(rename = "type")]
    pub media_type: String,
}

#[tool_router(router = compose_router, vis = "pub")]
impl JmapServer {
    /// Saves a new draft in the drafts mailbox. Nothing is sent.
    /// Give `in_reply_to_id` for a reply or `forward_id` for a forward, then send it with `send_draft`.
    #[tool(annotations(
        read_only_hint = false,
        destructive_hint = false,
        idempotent_hint = false,
        open_world_hint = false
    ))]
    async fn create_draft(
        &self,
        Parameters(mut args): Parameters<CreateDraftArgs>,
    ) -> Result<Json<DraftCreated>, ErrorData> {
        let source = match (args.in_reply_to_id.as_deref(), args.forward_id.as_deref()) {
            (Some(_), Some(_)) => {
                return Err(error::invalid(
                    "give in_reply_to_id or forward_id, not both",
                ));
            }
            (Some(id), None) | (None, Some(id)) => Some(id.to_owned()),
            (None, None) => None,
        };
        if args.reply_all && args.in_reply_to_id.is_none() {
            return Err(error::invalid("reply_all needs in_reply_to_id"));
        }
        if source.is_none() && args.body.is_none() && args.html_body.is_none() {
            return Err(error::invalid("give body, html_body or both"));
        }
        let target = account::resolve(
            self.connections(),
            args.account.as_deref(),
            Capability::Mail,
        )?;
        let drafts = mailbox::id_for_role(&target, "drafts").await?;
        let sender = identity(&target, args.identity_id.as_deref()).await?;
        let own = sender.email().unwrap_or_default().to_owned();
        let mut threading = None;
        if let Some(id) = source {
            let (original, files) = fetch_original(&target, &id).await?;
            threading = Some(apply_original(&mut args, &original, &own));
            if args.forward_id.is_some() {
                args.attachments.extend(files);
            }
        }
        let mut request = target
            .connection
            .client
            .build()
            .account_id(&target.account_id);
        let draft = request.set_email().create();
        draft
            .mailbox_ids([drafts.as_str()])
            .keywords(["$draft", "$seen"])
            .from([Address {
                email: own,
                name: sender
                    .name()
                    .filter(|name| !name.is_empty())
                    .map(str::to_owned),
            }]);
        if !args.to.is_empty() {
            draft.to(args.to);
        }
        if !args.cc.is_empty() {
            draft.cc(args.cc);
        }
        if !args.bcc.is_empty() {
            draft.bcc(args.bcc);
        }
        if let Some((in_reply_to, references)) = threading {
            if !in_reply_to.is_empty() {
                draft.in_reply_to(in_reply_to);
            }
            draft.references(references);
        }
        if let Some(subject) = args.subject {
            draft.subject(subject);
        }
        if let Some(text) = args.body {
            draft.body_value("text".to_owned(), text);
            draft.text_body(
                EmailBodyPart::new()
                    .part_id("text")
                    .content_type("text/plain"),
            );
        }
        if let Some(html) = args.html_body {
            draft.body_value("html".to_owned(), html);
            draft.html_body(
                EmailBodyPart::new()
                    .part_id("html")
                    .content_type("text/html"),
            );
        }
        for file in args.attachments {
            draft.attachment(
                EmailBodyPart::new()
                    .blob_id(file.blob_id)
                    .name(file.name)
                    .content_type(file.media_type),
            );
        }
        let create_id = draft
            .create_id()
            .ok_or_else(|| error::invalid("the client produced no creation ID"))?;
        let mut response = request
            .send_set_email()
            .await
            .map_err(|failure| error::jmap(&failure))?;
        let created = response
            .created(&create_id)
            .map_err(|failure| error::jmap(&failure))?;
        Ok(Json(DraftCreated {
            id: created.id().unwrap_or_default().to_owned(),
        }))
    }

    /// Lists the identities (`From` addresses) the account may send as.
    #[tool(annotations(read_only_hint = true, open_world_hint = false))]
    async fn list_identities(
        &self,
        Parameters(args): Parameters<AccountArgs>,
    ) -> Result<Json<IdentityList>, ErrorData> {
        let target = account::resolve(
            self.connections(),
            args.account.as_deref(),
            Capability::Submission,
        )?;
        let identities = identities(&target, None)
            .await?
            .iter()
            .map(|found| IdentityInfo {
                bcc: mail::addresses(found.bcc()),
                email: found.email().unwrap_or_default().to_owned(),
                id: found.id().unwrap_or_default().to_owned(),
                may_delete: found.may_delete(),
                name: found.name().unwrap_or_default().to_owned(),
                reply_to: mail::addresses(found.reply_to()),
                text_signature: found
                    .text_signature()
                    .filter(|signature| !signature.is_empty())
                    .map(str::to_owned),
            })
            .collect();
        Ok(Json(IdentityList { identities }))
    }

    /// Uploads a file to attach to a draft. Returns the blob ID for `create_draft`.
    #[tool(annotations(
        read_only_hint = false,
        destructive_hint = false,
        idempotent_hint = false,
        open_world_hint = false
    ))]
    async fn upload_attachment(
        &self,
        Parameters(args): Parameters<UploadAttachmentArgs>,
    ) -> Result<Json<Uploaded>, ErrorData> {
        let bytes = STANDARD
            .decode(args.content_base64.trim())
            .map_err(|failure| {
                error::invalid(format!("content_base64 is not base64: {failure}"))
            })?;
        let target = account::resolve(
            self.connections(),
            args.account.as_deref(),
            Capability::Mail,
        )?;
        let mut uploaded = target
            .connection
            .client
            .upload(Some(&target.account_id), bytes, Some(&args.media_type))
            .await
            .map_err(|failure| error::jmap(&failure))?;
        Ok(Json(Uploaded {
            media_type: uploaded.content_type().to_owned(),
            size: uploaded.size(),
            blob_id: uploaded.take_blob_id(),
        }))
    }
}

/// Fills a reply or forward from the original. Returns its `In-Reply-To` and `References`.
///
/// A forward has no `In-Reply-To`, but its `References` end with the original, so that
/// `send_draft` can mark the original `$forwarded`.
fn apply_original(
    args: &mut CreateDraftArgs,
    original: &Original,
    own: &str,
) -> (Vec<String>, Vec<String>) {
    let text = args.body.take().unwrap_or_default();
    if args.in_reply_to_id.is_some() {
        let (to, cc) = quote::reply_recipients(original, args.reply_all, own);
        if args.to.is_empty() {
            args.to = to;
        }
        if args.cc.is_empty() {
            args.cc = cc;
        }
        args.subject
            .get_or_insert_with(|| quote::prefixed("Re:", &original.subject));
        args.body = Some(quote::reply_body(&text, original));
        (original.message_id.clone(), quote::references(original))
    } else {
        args.subject
            .get_or_insert_with(|| quote::prefixed("Fwd:", &original.subject));
        args.body = Some(quote::forward_body(&text, original));
        (Vec::new(), quote::references(original))
    }
}

/// Fetches the message that a reply or forward is based on, with its attachments.
async fn fetch_original(
    target: &Target<'_>,
    id: &str,
) -> Result<(Original, Vec<DraftAttachment>), ErrorData> {
    let mut request = target
        .connection
        .client
        .build()
        .account_id(&target.account_id);
    let get = request.get_email().ids([id]).properties([
        EmailProperty::From,
        EmailProperty::To,
        EmailProperty::Cc,
        EmailProperty::ReplyTo,
        EmailProperty::Subject,
        EmailProperty::MessageId,
        EmailProperty::References,
        EmailProperty::SentAt,
        EmailProperty::TextBody,
        EmailProperty::BodyValues,
        EmailProperty::Attachments,
    ]);
    get.arguments()
        .fetch_text_body_values(true)
        .max_body_value_bytes(MAX_QUOTED_BYTES);
    let mut response = request
        .send_get_email()
        .await
        .map_err(|failure| error::jmap(&failure))?;
    let email = response
        .take_list()
        .into_iter()
        .next()
        .ok_or_else(|| error::invalid(format!("no message has the ID {id}")))?;
    let (text, _) = mail::body_text(&email, email.text_body().unwrap_or_default(), true);
    let files = mail::attachments(&email)
        .into_iter()
        .map(|file| DraftAttachment {
            blob_id: file.blob_id,
            media_type: file
                .media_type
                .unwrap_or_else(|| "application/octet-stream".to_owned()),
            name: file.name.unwrap_or_else(|| "attachment".to_owned()),
        })
        .collect();
    let original = Original {
        cc: mail::addresses(email.cc()),
        from: mail::addresses(email.from()),
        message_id: email.message_id().unwrap_or_default().to_vec(),
        references: email.references().unwrap_or_default().to_vec(),
        reply_to: mail::addresses(email.reply_to()),
        sent_at: mail::date(email.sent_at()),
        subject: email.subject().unwrap_or_default().to_owned(),
        text,
        to: mail::addresses(email.to()),
    };
    Ok((original, files))
}

/// Fetches the identities of an account, or only the one with the given ID.
///
/// # Errors
///
/// Fails if the request fails.
pub async fn identities(target: &Target<'_>, id: Option<&str>) -> Result<Vec<Identity>, ErrorData> {
    let mut request = target
        .connection
        .client
        .build()
        .account_id(&target.account_id);
    let get = request.get_identity().properties([
        Property::Id,
        Property::Name,
        Property::Email,
        Property::ReplyTo,
        Property::Bcc,
        Property::TextSignature,
        Property::MayDelete,
    ]);
    if let Some(wanted) = id {
        get.ids([wanted]);
    }
    let mut response = request
        .send_get_identity()
        .await
        .map_err(|failure| error::jmap(&failure))?;
    Ok(response.take_list())
}

/// Returns the identity with the given ID, or the first identity.
async fn identity(target: &Target<'_>, id: Option<&str>) -> Result<Identity, ErrorData> {
    identities(target, id)
        .await?
        .into_iter()
        .next()
        .ok_or_else(|| {
            id.map_or_else(
                || error::invalid("the account has no identity to send as"),
                |wanted| error::invalid(format!("no identity has the ID {wanted}")),
            )
        })
}
