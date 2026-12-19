//! Conversions from JMAP mail objects to the forms that tools report.

use chrono::DateTime;
use jmap_client::email::{Email, EmailAddress, EmailBodyPart};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// An email address with an optional display name.
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Address {
    /// The address itself.
    pub email: String,
    /// The display name.
    pub name: Option<String>,
}

impl From<Address> for EmailAddress {
    #[inline]
    fn from(address: Address) -> Self {
        match address.name {
            Some(name) => (name, address.email).into(),
            None => address.email.into(),
        }
    }
}

/// An attachment or inline part of a message.
#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Attachment {
    /// Blob ID to pass to `get_attachment`.
    pub blob_id: String,
    /// Content ID that HTML parts use to refer to inline images.
    pub cid: Option<String>,
    /// `attachment` or `inline`.
    pub disposition: Option<String>,
    /// Media type, such as `application/pdf`.
    #[serde(rename = "type")]
    pub media_type: Option<String>,
    /// File name.
    pub name: Option<String>,
    /// Size in bytes.
    pub size: usize,
}

/// A message as search results and threads show it.
#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    /// Carbon-copy recipients.
    pub cc: Vec<Address>,
    /// Senders.
    pub from: Vec<Address>,
    /// Whether the message has attachments.
    pub has_attachment: bool,
    /// Message ID.
    pub id: String,
    /// Keywords, such as `$seen`, `$flagged` or a label.
    pub keywords: Vec<String>,
    /// IDs of the mailboxes that hold the message.
    pub mailbox_ids: Vec<String>,
    /// Plain-text preview of the body.
    pub preview: Option<String>,
    /// When the server received the message, in RFC 3339 form.
    pub received_at: Option<String>,
    /// Size in bytes.
    pub size: usize,
    /// Matched text with `<mark>` tags, for a text search.
    pub snippet: Option<String>,
    /// Subject.
    pub subject: Option<String>,
    /// Thread ID.
    pub thread_id: Option<String>,
    /// Primary recipients.
    pub to: Vec<Address>,
}

/// Converts a list of JMAP addresses.
pub fn addresses(list: Option<&[EmailAddress]>) -> Vec<Address> {
    list.unwrap_or_default()
        .iter()
        .map(|address| Address {
            email: address.email().to_owned(),
            name: address.name().map(str::to_owned),
        })
        .collect()
}

/// Converts the attachments of a message.
pub fn attachments(email: &Email) -> Vec<Attachment> {
    email
        .attachments()
        .unwrap_or_default()
        .iter()
        .filter_map(|part| {
            Some(Attachment {
                blob_id: part.blob_id()?.to_owned(),
                cid: part.content_id().map(str::to_owned),
                disposition: part.content_disposition().map(str::to_owned),
                media_type: part.content_type().map(str::to_owned),
                name: part.name().map(str::to_owned),
                size: part.size(),
            })
        })
        .collect()
}

/// Formats a UTC timestamp in RFC 3339 form.
pub fn date(timestamp: Option<i64>) -> Option<String> {
    timestamp
        .and_then(|seconds| DateTime::from_timestamp(seconds, 0))
        .map(|moment| moment.to_rfc3339())
}

/// Joins the fetched values of the given body parts, converting HTML to text if asked.
///
/// Returns the text and whether the server truncated any part.
pub fn body_text(email: &Email, parts: &[EmailBodyPart], html_to_text: bool) -> (String, bool) {
    let mut text = String::new();
    let mut truncated = false;
    for part in parts {
        let Some(value) = part.part_id().and_then(|id| email.body_value(id)) else {
            continue;
        };
        truncated |= value.is_truncated();
        let is_html = part
            .content_type()
            .is_some_and(|kind| kind.eq_ignore_ascii_case("text/html"));
        if !text.is_empty() {
            text.push_str("\n\n");
        }
        if html_to_text && is_html {
            text.push_str(&html_text(value.value()));
        } else {
            text.push_str(value.value());
        }
    }
    (text, truncated)
}

/// Renders HTML as plain text with links kept as footnotes.
pub fn html_text(html: &str) -> String {
    html2text::from_read(html.as_bytes(), usize::MAX).unwrap_or_else(|_| html.to_owned())
}

/// Builds the summary of a message.
pub fn summary(email: &Email, snippet: Option<String>) -> Summary {
    let mut keywords: Vec<String> = email.keywords().into_iter().map(str::to_owned).collect();
    keywords.sort();
    let mut mailbox_ids: Vec<String> = email.mailbox_ids().into_iter().map(str::to_owned).collect();
    mailbox_ids.sort();
    Summary {
        cc: addresses(email.cc()),
        from: addresses(email.from()),
        has_attachment: email.has_attachment(),
        id: email.id().unwrap_or_default().to_owned(),
        keywords,
        mailbox_ids,
        preview: email.preview().map(str::to_owned),
        received_at: date(email.received_at()),
        size: email.size(),
        snippet,
        subject: email.subject().map(str::to_owned),
        thread_id: email.thread_id().map(str::to_owned),
        to: addresses(email.to()),
    }
}

#[cfg(test)]
mod tests {
    use super::{date, html_text};

    #[test]
    fn dates_are_rfc3339() {
        assert_eq!(date(Some(0)).unwrap(), "1970-01-01T00:00:00+00:00");
        assert_eq!(date(None), None);
    }

    #[test]
    fn html_becomes_text() {
        let text = html_text("<p>Hello <b>world</b></p><p>Bye</p>");
        assert!(text.contains("Hello"));
        assert!(text.contains("Bye"));
        assert!(!text.contains("<p>"));
    }
}
