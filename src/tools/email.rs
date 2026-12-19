//! Tools that read mail.

use crate::{
    account::{self, Target},
    capability::Capability,
    error,
    mail::{self, Address, Attachment, Summary},
    server::JmapServer,
    tools::mailbox,
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use chrono::DateTime;
use core::str;
use jmap_client::{
    core::{
        query::{Comparator, Filter},
        response::TaggedMethodResponse,
    },
    email::{
        BodyProperty, Email, Property,
        query::{Comparator as EmailComparator, Filter as EmailFilter},
    },
};
use rmcp::{
    ErrorData,
    handler::server::wrapper::{Json, Parameters},
    model::{CallToolResult, ContentBlock, ResourceContents},
    tool, tool_router,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Largest attachment that `get_attachment` returns, in bytes.
const MAX_ATTACHMENT_BYTES: usize = 10 * 1024 * 1024;
/// Default largest body that `get_email` returns, in bytes.
const DEFAULT_MAX_BODY_BYTES: usize = 200_000;
/// Default number of results of `search_emails`.
const DEFAULT_LIMIT: usize = 25;
/// Largest number of results of `search_emails`.
const MAX_LIMIT: usize = 200;
/// Properties that a summary needs.
const SUMMARY_PROPERTIES: [Property; 12] = [
    Property::Id,
    Property::ThreadId,
    Property::MailboxIds,
    Property::Keywords,
    Property::Size,
    Property::ReceivedAt,
    Property::From,
    Property::To,
    Property::Cc,
    Property::Subject,
    Property::Preview,
    Property::HasAttachment,
];

/// Which body `get_email` returns.
#[derive(Clone, Copy, Debug, Default, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum BodyFormat {
    /// The HTML body, as HTML.
    Html,
    /// No body.
    None,
    /// The plain-text body, or the HTML body converted to text.
    #[default]
    Text,
}

/// A full message.
#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct EmailDetail {
    /// Attachments and inline parts.
    pub attachments: Vec<Attachment>,
    /// Blind carbon-copy recipients, known only for sent messages and drafts.
    pub bcc: Vec<Address>,
    /// The body in the asked format.
    pub body: Option<String>,
    /// Whether the body was cut at `max_body_bytes`.
    pub body_truncated: bool,
    /// Carbon-copy recipients.
    pub cc: Vec<Address>,
    /// Senders.
    pub from: Vec<Address>,
    /// Message ID.
    pub id: String,
    /// `Message-ID` values of the messages this one replies to.
    pub in_reply_to: Vec<String>,
    /// Keywords, such as `$seen`, `$flagged` or a label.
    pub keywords: Vec<String>,
    /// IDs of the mailboxes that hold the message.
    pub mailbox_ids: Vec<String>,
    /// The `Message-ID` header values.
    pub message_id: Vec<String>,
    /// When the server received the message, in RFC 3339 form.
    pub received_at: Option<String>,
    /// `Message-ID` values of the earlier messages of the conversation.
    pub references: Vec<String>,
    /// Addresses that replies go to.
    pub reply_to: Vec<Address>,
    /// The `Sender` header.
    pub sender: Vec<Address>,
    /// The `Date` header, in RFC 3339 form.
    pub sent_at: Option<String>,
    /// Size in bytes.
    pub size: usize,
    /// Subject.
    pub subject: Option<String>,
    /// Thread ID.
    pub thread_id: Option<String>,
    /// Primary recipients.
    pub to: Vec<Address>,
}

/// Arguments of `get_attachment`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GetAttachmentArgs {
    /// Account selector from `list_accounts`. Omit it to use the primary account.
    pub account: Option<String>,
    /// Blob ID from the `attachments` of `get_email`.
    pub blob_id: String,
    /// Media type of the attachment, from `get_email`.
    #[serde(rename = "type")]
    pub media_type: Option<String>,
    /// File name of the attachment, from `get_email`.
    pub name: Option<String>,
}

/// Arguments of `get_email`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GetEmailArgs {
    /// Account selector from `list_accounts`. Omit it to use the primary account.
    pub account: Option<String>,
    /// Which body to return. The default is `text`.
    #[serde(default)]
    pub body: BodyFormat,
    /// Message ID.
    pub id: String,
    /// Largest body to return, in bytes. The default is 200000.
    pub max_body_bytes: Option<usize>,
}

/// Arguments of `get_thread`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GetThreadArgs {
    /// Account selector from `list_accounts`. Omit it to use the primary account.
    pub account: Option<String>,
    /// Thread ID.
    pub id: String,
}

/// Arguments of `search_emails`. All given conditions must match.
#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SearchEmailsArgs {
    /// Account selector from `list_accounts`. Omit it to use the primary account.
    pub account: Option<String>,
    /// Only messages received at or after this time, in RFC 3339 form.
    pub after: Option<String>,
    /// Sort oldest first instead of newest first.
    #[serde(default)]
    pub ascending: bool,
    /// Text in the `Bcc` header.
    pub bcc: Option<String>,
    /// Only messages received before this time, in RFC 3339 form.
    pub before: Option<String>,
    /// Text in the body.
    pub body: Option<String>,
    /// Text in the `Cc` header.
    pub cc: Option<String>,
    /// Return one message for each thread.
    #[serde(default)]
    pub collapse_threads: bool,
    /// Only flagged (true) or unflagged (false) messages.
    pub flagged: Option<bool>,
    /// Text in the `From` header.
    pub from: Option<String>,
    /// Only messages with (true) or without (false) attachments.
    pub has_attachment: Option<bool>,
    /// Only messages with this keyword or label.
    pub has_keyword: Option<String>,
    /// Number of results. The default is 25 and the largest is 200.
    pub limit: Option<usize>,
    /// Only messages in this mailbox ID.
    pub mailbox_id: Option<String>,
    /// Only messages in the mailbox with this role, such as `inbox`, `sent` or `trash`.
    pub mailbox_role: Option<String>,
    /// Only messages up to this size in bytes.
    pub max_size: Option<u32>,
    /// Only messages of at least this size in bytes.
    pub min_size: Option<u32>,
    /// Only messages without this keyword or label.
    pub not_keyword: Option<String>,
    /// Index of the first result, for paging.
    pub position: Option<i32>,
    /// Field to sort by. The default is `received_at`.
    #[serde(default)]
    pub sort: SortField,
    /// Text in the subject.
    pub subject: Option<String>,
    /// Text anywhere in the message: headers, body or attachments.
    pub text: Option<String>,
    /// Only messages in this thread ID.
    pub thread_id: Option<String>,
    /// Text in the `To` header.
    pub to: Option<String>,
    /// Only unread (true) or read (false) messages.
    pub unread: Option<bool>,
}

/// Result of `search_emails`.
#[derive(Debug, Serialize, JsonSchema)]
pub struct SearchResult {
    /// Matching messages, in sort order.
    pub emails: Vec<Summary>,
    /// Index of the first result.
    pub position: i32,
    /// Number of matching messages, if the server counted them.
    pub total: Option<usize>,
}

/// Field that search results are sorted by.
#[derive(Clone, Copy, Debug, Default, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SortField {
    /// The `From` header.
    From,
    /// When the server received the message.
    #[default]
    ReceivedAt,
    /// The `Date` header.
    SentAt,
    /// Size in bytes.
    Size,
    /// The subject.
    Subject,
    /// The `To` header.
    To,
}

/// Result of `get_thread`.
#[derive(Debug, Serialize, JsonSchema)]
pub struct ThreadResult {
    /// Messages of the thread, oldest first.
    pub emails: Vec<Summary>,
    /// Thread ID.
    pub id: String,
}

#[tool_router(router = email_router, vis = "pub")]
impl JmapServer {
    /// Returns a stored attachment or any blob by its ID.
    /// Text comes back as text, images as images, and other types as base64 resources.
    #[tool(annotations(read_only_hint = true, open_world_hint = false))]
    async fn get_attachment(
        &self,
        Parameters(args): Parameters<GetAttachmentArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let target = account::resolve(
            self.connections(),
            args.account.as_deref(),
            Capability::Mail,
        )?;
        let bytes = target
            .connection
            .download(&target.account_id, &args.blob_id)
            .await
            .map_err(|failure| error::invalid(format!("{failure:#}")))?;
        if bytes.len() > MAX_ATTACHMENT_BYTES {
            return Err(error::invalid(format!(
                "the attachment has {} bytes, more than the limit of {MAX_ATTACHMENT_BYTES}",
                bytes.len()
            )));
        }
        let media_type = args
            .media_type
            .unwrap_or_else(|| "application/octet-stream".to_owned());
        let content = attachment_content(&bytes, &media_type, args.name.as_deref());
        Ok(CallToolResult::success(vec![content]))
    }

    /// Returns one message with its headers, body and attachment list.
    #[tool(annotations(read_only_hint = true, open_world_hint = false))]
    async fn get_email(
        &self,
        Parameters(args): Parameters<GetEmailArgs>,
    ) -> Result<Json<EmailDetail>, ErrorData> {
        let target = account::resolve(
            self.connections(),
            args.account.as_deref(),
            Capability::Mail,
        )?;
        let limit = args.max_body_bytes.unwrap_or(DEFAULT_MAX_BODY_BYTES);
        let mut request = target
            .connection
            .client
            .build()
            .account_id(&target.account_id);
        let get = request
            .get_email()
            .ids([args.id.as_str()])
            .properties(detail_properties());
        let arguments = get.arguments();
        arguments
            .body_properties([
                BodyProperty::PartId,
                BodyProperty::BlobId,
                BodyProperty::Size,
                BodyProperty::Name,
                BodyProperty::Type,
                BodyProperty::Charset,
                BodyProperty::Disposition,
                BodyProperty::Cid,
            ])
            .max_body_value_bytes(limit);
        match args.body {
            BodyFormat::Text => {
                arguments.fetch_text_body_values(true);
            }
            BodyFormat::Html => {
                arguments.fetch_html_body_values(true);
            }
            BodyFormat::None => {}
        }
        let mut response = request
            .send_get_email()
            .await
            .map_err(|failure| error::jmap(&failure))?;
        let Some(email) = response.take_list().into_iter().next() else {
            return Err(error::invalid(format!("no message has the ID {}", args.id)));
        };
        Ok(Json(detail(&email, args.body)))
    }

    /// Returns every message of a thread, oldest first.
    #[tool(annotations(read_only_hint = true, open_world_hint = false))]
    async fn get_thread(
        &self,
        Parameters(args): Parameters<GetThreadArgs>,
    ) -> Result<Json<ThreadResult>, ErrorData> {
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
        request.get_thread().ids([args.id.as_str()]);
        let mut response = request
            .send_get_thread()
            .await
            .map_err(|failure| error::jmap(&failure))?;
        let Some(thread) = response.take_list().into_iter().next() else {
            return Err(error::invalid(format!("no thread has the ID {}", args.id)));
        };
        let emails = summaries(&target, thread.email_ids()).await?;
        Ok(Json(ThreadResult {
            emails,
            id: args.id,
        }))
    }

    /// Searches messages with JMAP filters: text, addresses, subject, dates, size, keywords and mailbox.
    /// Returns summaries with previews, newest first unless asked otherwise.
    #[tool(annotations(read_only_hint = true, open_world_hint = false))]
    async fn search_emails(
        &self,
        Parameters(args): Parameters<SearchEmailsArgs>,
    ) -> Result<Json<SearchResult>, ErrorData> {
        let target = account::resolve(
            self.connections(),
            args.account.as_deref(),
            Capability::Mail,
        )?;
        let mailbox_id = match (&args.mailbox_id, &args.mailbox_role) {
            (Some(_), Some(_)) => {
                return Err(error::invalid("give mailbox_id or mailbox_role, not both"));
            }
            (Some(id), None) => Some(id.clone()),
            (None, Some(role)) => Some(mailbox::id_for_role(&target, role).await?),
            (None, None) => None,
        };
        let conditions = conditions(&args, mailbox_id)?;
        let wants_snippets = args.text.is_some() || args.body.is_some() || args.subject.is_some();
        let limit = args.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT);
        let mut request = target
            .connection
            .client
            .build()
            .account_id(&target.account_id);
        let query = request.query_email();
        if !conditions.is_empty() {
            query.filter(Filter::and(conditions.clone()));
        }
        query
            .sort([sort_comparator(args.sort).is_ascending(args.ascending)])
            .position(args.position.unwrap_or(0_i32))
            .limit(limit)
            .calculate_total(true);
        query.arguments().collapse_threads(args.collapse_threads);
        let reference = query.result_reference();
        request
            .get_email()
            .ids_ref(reference.clone())
            .properties(SUMMARY_PROPERTIES);
        if wants_snippets {
            request
                .get_search_snippet()
                .filter(Filter::and(conditions))
                .email_ids_ref(reference);
        }
        let response = request
            .send()
            .await
            .map_err(|failure| error::jmap(&failure))?;
        search_result(response.unwrap_method_responses())
    }
}

/// Builds the content block for an attachment.
fn attachment_content(bytes: &[u8], media_type: &str, name: Option<&str>) -> ContentBlock {
    let lower = media_type.to_ascii_lowercase();
    let textual = lower.starts_with("text/")
        || [
            "json",
            "xml",
            "csv",
            "yaml",
            "javascript",
            "calendar",
            "vcard",
        ]
        .iter()
        .any(|marker| lower.contains(marker));
    if textual && let Ok(text) = str::from_utf8(bytes) {
        return ContentBlock::text(text);
    }
    let encoded = STANDARD.encode(bytes);
    if lower.starts_with("image/") {
        return ContentBlock::image(encoded, media_type);
    }
    let uri = format!("attachment:///{}", name.unwrap_or("attachment"));
    ContentBlock::resource(ResourceContents::blob(encoded, uri).with_mime_type(media_type))
}

/// Returns the filter conditions of a search.
fn conditions(
    args: &SearchEmailsArgs,
    mailbox_id: Option<String>,
) -> Result<Vec<EmailFilter>, ErrorData> {
    let mut list = Vec::new();
    list.extend(mailbox_id.map(EmailFilter::in_mailbox));
    list.extend(args.thread_id.clone().map(EmailFilter::in_thread));
    list.extend(args.text.clone().map(EmailFilter::text));
    list.extend(args.from.clone().map(EmailFilter::from));
    list.extend(args.to.clone().map(EmailFilter::to));
    list.extend(args.cc.clone().map(EmailFilter::cc));
    list.extend(args.bcc.clone().map(EmailFilter::bcc));
    list.extend(args.subject.clone().map(EmailFilter::subject));
    list.extend(args.body.clone().map(EmailFilter::body));
    list.extend(args.has_keyword.clone().map(EmailFilter::has_keyword));
    list.extend(args.not_keyword.clone().map(EmailFilter::not_keyword));
    list.extend(args.has_attachment.map(EmailFilter::has_attachment));
    list.extend(args.min_size.map(EmailFilter::min_size));
    list.extend(args.max_size.map(EmailFilter::max_size));
    list.extend(
        args.unread
            .map(|wanted| keyword_flag(wanted, "$seen", false)),
    );
    list.extend(
        args.flagged
            .map(|wanted| keyword_flag(wanted, "$flagged", true)),
    );
    if let Some(after) = &args.after {
        list.push(EmailFilter::after(timestamp(after)?));
    }
    if let Some(before) = &args.before {
        list.push(EmailFilter::before(timestamp(before)?));
    }
    Ok(list)
}

/// Returns the properties that a full message needs.
fn detail_properties() -> Vec<Property> {
    let mut properties = SUMMARY_PROPERTIES.to_vec();
    properties.extend([
        Property::MessageId,
        Property::InReplyTo,
        Property::References,
        Property::Sender,
        Property::Bcc,
        Property::ReplyTo,
        Property::SentAt,
        Property::TextBody,
        Property::HtmlBody,
        Property::Attachments,
        Property::BodyValues,
    ]);
    properties
}

/// Builds the full form of a message.
fn detail(email: &Email, format: BodyFormat) -> EmailDetail {
    let (body, body_truncated) = match format {
        BodyFormat::None => (None, false),
        BodyFormat::Text => {
            let (text, truncated) =
                mail::body_text(email, email.text_body().unwrap_or_default(), true);
            (Some(text), truncated)
        }
        BodyFormat::Html => {
            let (html, truncated) =
                mail::body_text(email, email.html_body().unwrap_or_default(), false);
            (Some(html), truncated)
        }
    };
    let summary = mail::summary(email, None);
    EmailDetail {
        attachments: mail::attachments(email),
        bcc: mail::addresses(email.bcc()),
        body,
        body_truncated,
        cc: summary.cc,
        from: summary.from,
        id: summary.id,
        in_reply_to: email.in_reply_to().unwrap_or_default().to_vec(),
        keywords: summary.keywords,
        mailbox_ids: summary.mailbox_ids,
        message_id: email.message_id().unwrap_or_default().to_vec(),
        received_at: summary.received_at,
        references: email.references().unwrap_or_default().to_vec(),
        reply_to: mail::addresses(email.reply_to()),
        sender: mail::addresses(email.sender()),
        sent_at: mail::date(email.sent_at()),
        size: summary.size,
        subject: summary.subject,
        thread_id: summary.thread_id,
        to: summary.to,
    }
}

/// Returns a keyword condition for a yes-or-no flag such as unread or flagged.
fn keyword_flag(wanted: bool, keyword: &str, present_when: bool) -> EmailFilter {
    if wanted == present_when {
        EmailFilter::has_keyword(keyword)
    } else {
        EmailFilter::not_keyword(keyword)
    }
}

/// Reads the responses of a search request.
fn search_result(responses: Vec<TaggedMethodResponse>) -> Result<Json<SearchResult>, ErrorData> {
    let mut pending = responses.into_iter();
    let (Some(query_response), Some(get_response)) = (pending.next(), pending.next()) else {
        return Err(error::invalid("the server sent too few responses"));
    };
    let query = query_response
        .unwrap_query_email()
        .map_err(|failure| error::jmap(&failure))?;
    let mut get = get_response
        .unwrap_get_email()
        .map_err(|failure| error::jmap(&failure))?;
    let snippets = pending
        .next()
        .map(TaggedMethodResponse::unwrap_get_search_snippet)
        .transpose()
        .map_err(|failure| error::jmap(&failure))?;
    let mut found = get.take_list();
    let emails = query
        .ids()
        .iter()
        .filter_map(|id| {
            let index = found
                .iter()
                .position(|email| email.id() == Some(id.as_str()))?;
            let email = found.swap_remove(index);
            let snippet = snippets
                .as_ref()
                .and_then(|list| list.snippet(id))
                .and_then(|found_snippet| {
                    found_snippet.preview().or_else(|| found_snippet.subject())
                })
                .map(str::to_owned);
            Some(mail::summary(&email, snippet))
        })
        .collect();
    Ok(Json(SearchResult {
        emails,
        position: query.position(),
        total: query.total(),
    }))
}

/// Returns the sort comparator for a field.
fn sort_comparator(field: SortField) -> Comparator<EmailComparator> {
    match field {
        SortField::From => EmailComparator::from(),
        SortField::ReceivedAt => EmailComparator::received_at(),
        SortField::SentAt => EmailComparator::sent_at(),
        SortField::Size => EmailComparator::size(),
        SortField::Subject => EmailComparator::subject(),
        SortField::To => EmailComparator::to(),
    }
}

/// Fetches summaries of messages, keeping the given order.
async fn summaries(target: &Target<'_>, ids: &[String]) -> Result<Vec<Summary>, ErrorData> {
    let mut request = target
        .connection
        .client
        .build()
        .account_id(&target.account_id);
    request
        .get_email()
        .ids(ids.iter().map(String::as_str))
        .properties(SUMMARY_PROPERTIES);
    let mut response = request
        .send_get_email()
        .await
        .map_err(|failure| error::jmap(&failure))?;
    let mut found = response.take_list();
    Ok(ids
        .iter()
        .filter_map(|id| {
            let index = found
                .iter()
                .position(|email| email.id() == Some(id.as_str()))?;
            Some(mail::summary(&found.swap_remove(index), None))
        })
        .collect())
}

/// Parses an RFC 3339 time into a UTC timestamp.
fn timestamp(value: &str) -> Result<i64, ErrorData> {
    DateTime::parse_from_rfc3339(value)
        .map(|moment| moment.timestamp())
        .map_err(|failure| error::invalid(format!("{value} is not an RFC 3339 time: {failure}")))
}

#[cfg(test)]
mod tests {
    use super::{SearchEmailsArgs, attachment_content, conditions, timestamp};
    use rmcp::model::ContentBlock;

    #[test]
    fn timestamps_parse_with_offsets() {
        assert_eq!(timestamp("1970-01-01T01:00:00+01:00").unwrap(), 0);
        timestamp("yesterday").unwrap_err();
    }

    #[test]
    fn unread_and_flagged_become_keywords() {
        let args = SearchEmailsArgs {
            unread: Some(true),
            flagged: Some(true),
            ..SearchEmailsArgs::default()
        };
        let json = serde_json::to_string(&conditions(&args, None).unwrap()).unwrap();
        assert!(json.contains(r#""notKeyword":"$seen""#), "{json}");
        assert!(json.contains(r#""hasKeyword":"$flagged""#), "{json}");
    }

    #[test]
    fn text_attachments_are_text() {
        let content = attachment_content(b"a,b\n1,2\n", "text/csv", Some("data.csv"));
        assert!(matches!(content, ContentBlock::Text(_)));
    }

    #[test]
    fn binary_attachments_are_resources() {
        let content = attachment_content(&[0, 159, 146, 150], "application/pdf", Some("a.pdf"));
        assert!(matches!(content, ContentBlock::Resource(_)));
    }
}
