//! Recipients, subjects and quoted bodies for replies and forwards.

use crate::mail::Address;

/// The parts of an original message that a reply or forward reuses.
#[derive(Debug, Default)]
pub struct Original {
    /// Carbon-copy recipients.
    pub cc: Vec<Address>,
    /// Senders.
    pub from: Vec<Address>,
    /// `Message-ID` values.
    pub message_id: Vec<String>,
    /// `References` values.
    pub references: Vec<String>,
    /// Addresses that replies go to.
    pub reply_to: Vec<Address>,
    /// The `Date` header, in RFC 3339 form.
    pub sent_at: Option<String>,
    /// Subject.
    pub subject: String,
    /// Plain-text body.
    pub text: String,
    /// Primary recipients.
    pub to: Vec<Address>,
}

/// Adds a prefix such as `Re:` unless the subject already starts with it.
pub fn prefixed(prefix: &str, subject: &str) -> String {
    let trimmed = subject.trim_start();
    let has_prefix = trimmed
        .get(..prefix.len())
        .is_some_and(|start| start.eq_ignore_ascii_case(prefix));
    if has_prefix {
        trimmed.to_owned()
    } else {
        format!("{prefix} {trimmed}")
    }
}

/// Returns the body of a forward: the user's text, then the original with its headers.
pub fn forward_body(text: &str, original: &Original) -> String {
    format!(
        "{text}\n\n---------- Forwarded message ----------\nFrom: {}\nDate: {}\nSubject: {}\nTo: {}\n\n{}",
        list(&original.from),
        original.sent_at.as_deref().unwrap_or(""),
        original.subject,
        list(&original.to),
        original.text,
    )
}

/// Returns the `References` of a reply: the original's references, then its `Message-ID`.
pub fn references(original: &Original) -> Vec<String> {
    original
        .references
        .iter()
        .chain(&original.message_id)
        .cloned()
        .collect()
}

/// Returns the body of a reply: the user's text, then the original quoted with `>`.
pub fn reply_body(text: &str, original: &Original) -> String {
    let quoted: Vec<String> = original
        .text
        .lines()
        .map(|line| {
            if line.is_empty() {
                ">".to_owned()
            } else {
                format!("> {line}")
            }
        })
        .collect();
    format!(
        "{text}\n\nOn {}, {} wrote:\n{}\n",
        original.sent_at.as_deref().unwrap_or("an earlier date"),
        list(&original.from),
        quoted.join("\n"),
    )
}

/// Returns the `To` and `Cc` of a reply, leaving out the user's own address.
pub fn reply_recipients(original: &Original, all: bool, own: &str) -> (Vec<Address>, Vec<Address>) {
    let primary = if original.reply_to.is_empty() {
        &original.from
    } else {
        &original.reply_to
    };
    let mut seen = vec![own.to_ascii_lowercase()];
    let mut take = |addresses: &[Address]| {
        addresses
            .iter()
            .filter(|address| {
                let key = address.email.to_ascii_lowercase();
                let fresh = !seen.contains(&key);
                seen.push(key);
                fresh
            })
            .cloned()
            .collect::<Vec<_>>()
    };
    let to = take(primary);
    let cc = if all {
        let mut others = original.to.clone();
        others.extend(original.cc.iter().cloned());
        take(&others)
    } else {
        Vec::new()
    };
    if to.is_empty() && !cc.is_empty() {
        return (cc, Vec::new());
    }
    (to, cc)
}

/// Formats addresses for a header line.
fn list(addresses: &[Address]) -> String {
    addresses
        .iter()
        .map(|address| {
            address.name.as_ref().map_or_else(
                || address.email.clone(),
                |name| format!("{name} <{}>", address.email),
            )
        })
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use super::{Original, forward_body, prefixed, references, reply_body, reply_recipients};
    use crate::mail::Address;

    fn address(email: &str) -> Address {
        Address {
            email: email.to_owned(),
            name: None,
        }
    }

    fn emails(addresses: &[Address]) -> Vec<&str> {
        addresses
            .iter()
            .map(|address| address.email.as_str())
            .collect()
    }

    fn original() -> Original {
        Original {
            cc: vec![address("carol@example.org"), address("ME@example.org")],
            from: vec![address("bob@example.org")],
            message_id: vec!["b@example.org".to_owned()],
            references: vec!["a@example.org".to_owned()],
            reply_to: Vec::new(),
            sent_at: Some("2026-03-01T09:00:00+00:00".to_owned()),
            subject: "Plans".to_owned(),
            text: "Line one\n\nLine two".to_owned(),
            to: vec![address("me@example.org"), address("dave@example.org")],
        }
    }

    #[test]
    fn prefix_is_added_once() {
        assert_eq!(prefixed("Re:", "Plans"), "Re: Plans");
        assert_eq!(prefixed("Re:", "RE: Plans"), "RE: Plans");
        assert_eq!(prefixed("Fwd:", "Re: Plans"), "Fwd: Re: Plans");
    }

    #[test]
    fn reply_goes_to_the_sender() {
        let (to, cc) = reply_recipients(&original(), false, "me@example.org");
        assert_eq!(emails(&to), ["bob@example.org"]);
        assert!(cc.is_empty());
    }

    #[test]
    fn reply_all_copies_everyone_but_me() {
        let (to, cc) = reply_recipients(&original(), true, "me@example.org");
        assert_eq!(emails(&to), ["bob@example.org"]);
        assert_eq!(emails(&cc), ["dave@example.org", "carol@example.org"]);
    }

    #[test]
    fn reply_to_header_wins() {
        let mut message = original();
        message.reply_to = vec![address("list@example.org")];
        let (to, _) = reply_recipients(&message, false, "me@example.org");
        assert_eq!(to[0].email, "list@example.org");
    }

    #[test]
    fn reply_quotes_every_line() {
        let body = reply_body("Sounds good.", &original());
        assert!(body.starts_with("Sounds good.\n\nOn 2026-03-01"));
        assert!(body.contains("> Line one\n>\n> Line two"));
    }

    #[test]
    fn forward_keeps_the_original_headers() {
        let body = forward_body("FYI", &original());
        assert!(body.contains("From: bob@example.org"));
        assert!(body.contains("Subject: Plans"));
        assert!(body.ends_with("Line one\n\nLine two"));
    }

    #[test]
    fn references_end_with_the_message_id() {
        assert_eq!(references(&original()), ["a@example.org", "b@example.org"]);
    }
}
