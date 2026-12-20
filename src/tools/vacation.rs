//! Tools that read and set the automatic vacation reply.

use crate::{
    account::{self, Target},
    capability::Capability,
    error, mail,
    server::JmapServer,
    tools::AccountArgs,
};
use chrono::DateTime;
use jmap_client::vacation_response::VacationResponse;
use rmcp::{
    ErrorData,
    handler::server::wrapper::{Json, Parameters},
    tool, tool_router,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// The ID of the only vacation response of an account.
const SINGLETON: &str = "singleton";

/// Arguments of `set_vacation`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetVacationArgs {
    /// Account selector from `list_accounts`. Omit it to use the primary account.
    pub account: Option<String>,
    /// Plain-text reply.
    pub body: Option<String>,
    /// Turn the reply on or off.
    pub enabled: bool,
    /// Start of the reply period, in RFC 3339 form. Omit it to start now.
    pub from_date: Option<String>,
    /// HTML reply.
    pub html_body: Option<String>,
    /// Subject of the reply. Omit it to let the server choose one.
    pub subject: Option<String>,
    /// End of the reply period, in RFC 3339 form. Omit it for no end.
    pub to_date: Option<String>,
}

/// The automatic vacation reply of an account.
#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Vacation {
    /// Plain-text reply.
    pub body: Option<String>,
    /// Whether the reply is on.
    pub enabled: bool,
    /// Start of the reply period.
    pub from_date: Option<String>,
    /// HTML reply.
    pub html_body: Option<String>,
    /// Subject of the reply.
    pub subject: Option<String>,
    /// End of the reply period.
    pub to_date: Option<String>,
}

#[tool_router(router = vacation_router, vis = "pub")]
impl JmapServer {
    /// Shows the automatic vacation reply.
    #[tool(annotations(
        read_only_hint = true,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = false
    ))]
    async fn get_vacation(
        &self,
        Parameters(args): Parameters<AccountArgs>,
    ) -> Result<Json<Vacation>, ErrorData> {
        let target = account::resolve(
            self.connections(),
            args.account.as_deref(),
            Capability::Vacation,
        )?;
        fetch(&target).await.map(Json)
    }

    /// Replaces the automatic vacation reply. Fields left out are cleared.
    #[tool(annotations(
        read_only_hint = false,
        destructive_hint = true,
        idempotent_hint = true,
        open_world_hint = false
    ))]
    async fn set_vacation(
        &self,
        Parameters(args): Parameters<SetVacationArgs>,
    ) -> Result<Json<Vacation>, ErrorData> {
        if args.enabled && args.body.is_none() && args.html_body.is_none() {
            return Err(error::invalid("give body, html_body or both"));
        }
        let from_date = timestamp("from_date", args.from_date.as_deref())?;
        let to_date = timestamp("to_date", args.to_date.as_deref())?;
        let target = account::resolve(
            self.connections(),
            args.account.as_deref(),
            Capability::Vacation,
        )?;
        let mut request = target
            .connection
            .client
            .build()
            .account_id(&target.account_id);
        request
            .set_vacation_response()
            .update(SINGLETON)
            .is_enabled(args.enabled)
            .from_date(from_date)
            .to_date(to_date)
            .subject(args.subject)
            .text_body(args.body)
            .html_body(args.html_body);
        request
            .send_set_vacation_response()
            .await
            .and_then(|mut response| response.updated(SINGLETON))
            .map_err(|failure| error::jmap(&failure))?;
        fetch(&target).await.map(Json)
    }
}

/// Fetches the vacation response of an account.
async fn fetch(target: &Target<'_>) -> Result<Vacation, ErrorData> {
    let mut request = target
        .connection
        .client
        .build()
        .account_id(&target.account_id);
    request.get_vacation_response().ids([SINGLETON]);
    let found: Option<VacationResponse> = request
        .send_get_vacation_response()
        .await
        .map_err(|failure| error::jmap(&failure))?
        .take_list()
        .into_iter()
        .next();
    Ok(found.map_or_else(
        || Vacation {
            body: None,
            enabled: false,
            from_date: None,
            html_body: None,
            subject: None,
            to_date: None,
        },
        |response| Vacation {
            body: response.text_body().map(str::to_owned),
            enabled: response.is_enabled(),
            from_date: mail::date(response.from_date()),
            html_body: response.html_body().map(str::to_owned),
            subject: response.subject().map(str::to_owned),
            to_date: mail::date(response.to_date()),
        },
    ))
}

/// Parses an optional RFC 3339 time into a Unix timestamp.
fn timestamp(field: &str, text: Option<&str>) -> Result<Option<i64>, ErrorData> {
    text.map(|value| {
        DateTime::parse_from_rfc3339(value)
            .map(|moment| moment.timestamp())
            .map_err(|failure| {
                error::invalid(format!("{field} is not an RFC 3339 time: {failure}"))
            })
    })
    .transpose()
}
