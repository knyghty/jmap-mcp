//! A tool that shows when someone is busy.

use crate::{account, capability::Capability, error, server::JmapServer, tools::raw};
use rmcp::{
    ErrorData,
    handler::server::wrapper::{Json, Parameters},
    tool, tool_router,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Capabilities that availability methods use.
const USING: &[&str] = &[
    "urn:ietf:params:jmap:core",
    "urn:ietf:params:jmap:calendars",
    "urn:ietf:params:jmap:principals",
    "urn:ietf:params:jmap:principals:availability",
];

/// Arguments of `get_availability`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AvailabilityArgs {
    /// Account selector from `list_accounts`. Omit it to use the primary account.
    pub account: Option<String>,
    /// Email address of another person. Omit it for the user's own free/busy. Looking up other
    /// people needs a server that allows directory queries.
    pub email: Option<String>,
    /// End of the range, as a UTC time such as `2026-03-02T00:00:00Z`.
    pub end: String,
    /// Start of the range, as a UTC time such as `2026-03-01T00:00:00Z`.
    pub start: String,
}

/// Busy periods of a person.
#[derive(Debug, Serialize, JsonSchema)]
pub struct Availability {
    /// `BusyPeriod` objects with `utcStart`, `utcEnd` and `busyStatus`.
    pub busy: Vec<Value>,
}

#[tool_router(router = availability_router, vis = "pub")]
impl JmapServer {
    /// Shows when a person is busy between two times. It shows no event details.
    #[tool(annotations(
        read_only_hint = true,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = false
    ))]
    async fn get_availability(
        &self,
        Parameters(args): Parameters<AvailabilityArgs>,
    ) -> Result<Json<Availability>, ErrorData> {
        let target = account::resolve(
            self.connections(),
            args.account.as_deref(),
            Capability::Availability,
        )?;
        let principal = if let Some(email) = &args.email {
            let query = raw::fields([("filter", Some(json!({ "email": email })))]);
            let found = raw::call(&target, USING, "Principal/query", query).await?;
            found.get("ids").and_then(|ids| ids.get(0)).cloned()
        } else {
            target
                .connection
                .account_capability(
                    &target.account_id,
                    "urn:ietf:params:jmap:principals",
                    "currentUserPrincipalId",
                )
                .await
                .map_err(|failure| error::invalid(format!("{failure:#}")))?
        }
        .ok_or_else(|| error::invalid("no principal matches"))?;
        let request = raw::fields([
            ("id", Some(principal)),
            ("utcStart", Some(Value::String(args.start))),
            ("utcEnd", Some(Value::String(args.end))),
            ("showDetails", Some(Value::Bool(false))),
        ]);
        let response = raw::call(&target, USING, "Principal/getAvailability", request).await?;
        let busy = response
            .get("list")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        Ok(Json(Availability { busy }))
    }
}
