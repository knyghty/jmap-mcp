//! Asks the user to approve an action that sends mail.

use crate::{confirm::Approval, error, http::Subject, server::JmapServer};
use http::request::Parts;
use rmcp::{
    ErrorData, RoleServer,
    service::{ElicitationError, ElicitationMode, RequestContext},
};
use schemars::JsonSchema;
use serde::Deserialize;

/// The user's answer to an approval prompt.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct SendApproval {
    /// Send it.
    pub send: bool,
}

rmcp::elicit_safe!(SendApproval);

/// What the tool does next.
#[derive(Debug, PartialEq, Eq)]
pub enum Decision {
    /// The user approved, or approval is off.
    Approved,
    /// Return this token, which the model passes back once the user approves the preview.
    Confirm(String),
    /// The user said no.
    Declined,
}

/// Asks the user through elicitation, or else issues or redeems a one-time token.
///
/// Over HTTP, a token works only for the user whose access token asked for it.
///
/// # Errors
///
/// Fails if the client cannot be asked, or the token is unknown, used, expired or for another
/// action.
pub async fn decide(
    server: &JmapServer,
    context: &RequestContext<RoleServer>,
    approval: Approval,
    token: Option<&str>,
    question: String,
) -> Result<Decision, ErrorData> {
    if !server.confirm_sends() {
        return Ok(Decision::Approved);
    }
    let can_ask = context
        .protocol_version()
        .is_none_or(|version| version.has_initialize())
        && context
            .peer
            .supported_elicitation_modes()
            .contains(&ElicitationMode::Form);
    if can_ask {
        return match context.peer.elicit::<SendApproval>(question).await {
            Ok(Some(SendApproval { send: true })) => Ok(Decision::Approved),
            Err(ElicitationError::Service(failure)) => Err(error::invalid(format!(
                "could not ask the user to approve: {failure}"
            ))),
            Ok(_) | Err(_) => Ok(Decision::Declined),
        };
    }
    let bound = Approval {
        subject: context
            .extensions
            .get::<Parts>()
            .and_then(|parts| parts.extensions.get::<Subject>())
            .map(|found| found.0.clone()),
        ..approval
    };
    match token {
        Some(given) if server.confirmations().redeem(given, &bound) => Ok(Decision::Approved),
        Some(_) => Err(error::invalid(
            "the confirmation token is unknown, used, expired or for another action",
        )),
        None => server
            .confirmations()
            .issue(bound)
            .map(Decision::Confirm)
            .map_err(|failure| error::invalid(format!("could not make a token: {failure}"))),
    }
}
