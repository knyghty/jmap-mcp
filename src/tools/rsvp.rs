//! A tool that answers an invitation, after the user approves the reply.

use crate::{
    account::Target,
    confirm::Approval,
    error,
    server::JmapServer,
    tools::{
        approve::{self, Decision},
        calendar::{self, USING},
        event, raw,
    },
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

/// An answer to an invitation.
#[derive(Clone, Copy, Debug, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Answer {
    /// The user will attend.
    Accepted,
    /// The user will not attend.
    Declined,
    /// The user may attend.
    Tentative,
}

impl Answer {
    /// Returns the `JSCalendar` participation status.
    const fn status(self) -> &'static str {
        match self {
            Self::Accepted => "accepted",
            Self::Declined => "declined",
            Self::Tentative => "tentative",
        }
    }
}

/// Arguments of `rsvp_event`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RsvpArgs {
    /// Account selector from `list_accounts`. Omit it to use the primary account.
    pub account: Option<String>,
    /// The answer.
    pub answer: Answer,
    /// Token from an earlier call that returned `status: "confirm"`, after the user approved it.
    pub confirmation_token: Option<String>,
    /// Event ID.
    pub id: String,
}

/// Result of `rsvp_event`.
#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RsvpOutcome {
    /// Token to pass back, only with `status: "confirm"`.
    pub confirmation_token: Option<String>,
    /// The organizer who receives the reply.
    pub organizer: Option<String>,
    /// `sent`; `confirm` when the user must approve first; or `declined`.
    pub status: &'static str,
}

#[tool_router(router = rsvp_router, vis = "pub")]
impl JmapServer {
    /// Answers an invitation and emails the reply to the organizer. The user approves the reply
    /// first. When the client cannot ask the user, the first call returns a token: show the
    /// user what will be sent, and call again with the token only after they approve it.
    #[tool(annotations(
        read_only_hint = false,
        destructive_hint = false,
        idempotent_hint = false,
        open_world_hint = true
    ))]
    async fn rsvp_event(
        &self,
        context: RequestContext<RoleServer>,
        Parameters(args): Parameters<RsvpArgs>,
    ) -> Result<Json<RsvpOutcome>, ErrorData> {
        let target = calendar::resolve(self, args.account.as_deref())?;
        let found = event::get(&target, json!([&args.id]))
            .await?
            .into_iter()
            .next()
            .ok_or_else(|| error::invalid(format!("no event has the ID {}", args.id)))?;
        let participants = found
            .get("participants")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let own = own_addresses(&target).await?;
        let participant = participants
            .iter()
            .find(|(_, person)| {
                addresses(person)
                    .iter()
                    .any(|address| own.contains(address))
            })
            .map(|(id, _)| id.clone())
            .ok_or_else(|| error::invalid("the user is not a participant of this event"))?;
        let organizer = participants
            .values()
            .find(|person| {
                person
                    .get("roles")
                    .is_some_and(|roles| roles.get("owner") == Some(&Value::Bool(true)))
            })
            .and_then(|person| addresses(person).into_iter().next());
        let reply = args.answer.status();
        let question = format!(
            "Reply {reply} to \"{}\"? The server emails the reply to {}.",
            found.get("title").and_then(Value::as_str).unwrap_or(""),
            organizer.as_deref().unwrap_or("the organizer"),
        );
        let approval = Approval {
            account_id: target.account_id.clone(),
            action: format!("rsvp {} {participant} {reply}", args.id),
            connection: target.connection.name.clone(),
            subject: None,
        };
        let token = args.confirmation_token.as_deref();
        let outcome = |status, confirmation_token| RsvpOutcome {
            confirmation_token,
            organizer: organizer.clone(),
            status,
        };
        match approve::decide(self, &context, approval, token, question).await? {
            Decision::Approved => {}
            Decision::Confirm(issued) => return Ok(Json(outcome("confirm", Some(issued)))),
            Decision::Declined => return Ok(Json(outcome("declined", None))),
        }
        let key = format!("participants/{participant}/participationStatus");
        let update = raw::fields([
            ("update", Some(json!({&args.id: {key: reply}}))),
            ("sendSchedulingMessages", Some(Value::Bool(true))),
        ]);
        let response = raw::call(&target, USING, "CalendarEvent/set", update).await?;
        raw::updated(&response, &args.id)?;
        Ok(Json(outcome("sent", None)))
    }
}

/// Returns the lower-case email addresses of a participant.
///
/// `JSCalendar` 2.0 has `calendarAddress`, and RFC 8984 has `sendTo` and `email`.
fn addresses(person: &Value) -> Vec<String> {
    let uris = person
        .get("calendarAddress")
        .and_then(Value::as_str)
        .into_iter()
        .chain(
            person
                .get("sendTo")
                .and_then(Value::as_object)
                .into_iter()
                .flat_map(Map::values)
                .filter_map(Value::as_str),
        )
        .filter_map(|uri| uri.strip_prefix("mailto:"));
    person
        .get("email")
        .and_then(Value::as_str)
        .into_iter()
        .chain(uris)
        .map(str::to_ascii_lowercase)
        .collect()
}

/// Returns the lower-case addresses the user takes part in events as.
async fn own_addresses(target: &Target<'_>) -> Result<Vec<String>, ErrorData> {
    let response = raw::call(target, USING, "ParticipantIdentity/get", Map::new()).await?;
    let mut own: Vec<String> = response
        .get("list")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .flat_map(addresses)
        .collect();
    own.push(
        target
            .connection
            .client
            .session()
            .username()
            .to_ascii_lowercase(),
    );
    Ok(own)
}

#[cfg(test)]
mod tests {
    use super::addresses;
    use serde_json::json;

    #[test]
    fn addresses_come_from_every_form() {
        let person = json!({
            "email": "Ada@Example.org",
            "calendarAddress": "mailto:ada@one.example",
            "sendTo": {"imip": "mailto:ada@two.example"},
        });
        assert_eq!(
            addresses(&person),
            ["ada@example.org", "ada@one.example", "ada@two.example"]
        );
    }
}
