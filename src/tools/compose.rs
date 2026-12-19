//! Tools that write drafts and upload attachments, and list sending identities.

use crate::{
    account::{self, Target},
    capability::Capability,
    error,
    mail::{self, Address},
    server::JmapServer,
    tools::{AccountArgs, mailbox},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use jmap_client::{
    core::set::SetObject as _,
    email::EmailBodyPart,
    identity::{Identity, Property},
};
use rmcp::{
    ErrorData,
    handler::server::wrapper::{Json, Parameters},
    tool, tool_router,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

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
    /// Carbon-copy recipients.
    #[serde(default)]
    pub cc: Vec<Address>,
    /// HTML body. With `body` too, the message carries both.
    pub html_body: Option<String>,
    /// Identity ID from `list_identities` to send as. Omit it to use the first identity.
    pub identity_id: Option<String>,
    /// Subject.
    pub subject: Option<String>,
    /// Primary recipients.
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
    #[tool(annotations(
        read_only_hint = false,
        destructive_hint = false,
        idempotent_hint = false,
        open_world_hint = false
    ))]
    async fn create_draft(
        &self,
        Parameters(args): Parameters<CreateDraftArgs>,
    ) -> Result<Json<DraftCreated>, ErrorData> {
        if args.body.is_none() && args.html_body.is_none() {
            return Err(error::invalid("give body, html_body or both"));
        }
        let target = account::resolve(
            self.connections(),
            args.account.as_deref(),
            Capability::Mail,
        )?;
        let drafts = mailbox::id_for_role(&target, "drafts").await?;
        let sender = identity(&target, args.identity_id.as_deref()).await?;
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
                email: sender.email().unwrap_or_default().to_owned(),
                name: sender
                    .name()
                    .filter(|name| !name.is_empty())
                    .map(str::to_owned),
            }])
            .to(args.to)
            .cc(args.cc)
            .bcc(args.bcc);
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
