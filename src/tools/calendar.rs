//! Tools that manage calendars.

use crate::{
    account::{self, Target},
    capability::Capability,
    server::JmapServer,
    tools::{AccountArgs, raw},
};
use rmcp::{
    ErrorData,
    handler::server::wrapper::{Json, Parameters},
    tool, tool_router,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

/// Capabilities that calendar methods use.
pub const USING: &[&str] = &[
    "urn:ietf:params:jmap:core",
    "urn:ietf:params:jmap:calendars",
];

/// Result of `list_calendars`.
#[derive(Debug, Serialize, JsonSchema)]
pub struct CalendarList {
    /// Calendar objects as the server describes them (JMAP Calendars).
    pub calendars: Vec<Value>,
}

/// Arguments of `create_calendar`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateCalendarArgs {
    /// Account selector from `list_accounts`. Omit it to use the primary account.
    pub account: Option<String>,
    /// CSS color, such as `#3a87ad`.
    pub color: Option<String>,
    /// Description.
    pub description: Option<String>,
    /// Name.
    pub name: String,
}

/// Arguments of `delete_calendar`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeleteCalendarArgs {
    /// Account selector from `list_accounts`. Omit it to use the primary account.
    pub account: Option<String>,
    /// Calendar ID.
    pub id: String,
    /// Also delete the events in it. Without this, the server refuses to delete a calendar with events.
    #[serde(default)]
    pub remove_events: bool,
}

/// Result of a tool that changes one object.
#[derive(Debug, Serialize, JsonSchema)]
pub struct Changed {
    /// Object ID.
    pub id: String,
}

/// Arguments of `update_calendar`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateCalendarArgs {
    /// Account selector from `list_accounts`. Omit it to use the primary account.
    pub account: Option<String>,
    /// New CSS color.
    pub color: Option<String>,
    /// New description.
    pub description: Option<String>,
    /// Calendar ID.
    pub id: String,
    /// New name.
    pub name: Option<String>,
}

#[tool_router(router = calendar_router, vis = "pub")]
impl JmapServer {
    /// Lists calendars with their names, colors and the user's rights.
    #[tool(annotations(
        read_only_hint = true,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = false
    ))]
    async fn list_calendars(
        &self,
        Parameters(args): Parameters<AccountArgs>,
    ) -> Result<Json<CalendarList>, ErrorData> {
        let target = resolve(self, args.account.as_deref())?;
        let response = raw::call(&target, USING, "Calendar/get", Map::new()).await?;
        let calendars = response
            .get("list")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        Ok(Json(CalendarList { calendars }))
    }

    /// Creates a calendar.
    #[tool(annotations(
        read_only_hint = false,
        destructive_hint = false,
        idempotent_hint = false,
        open_world_hint = false
    ))]
    async fn create_calendar(
        &self,
        Parameters(args): Parameters<CreateCalendarArgs>,
    ) -> Result<Json<Changed>, ErrorData> {
        let target = resolve(self, args.account.as_deref())?;
        let calendar = raw::fields([
            ("name", Some(json!(args.name))),
            ("color", args.color.map(Value::String)),
            ("description", args.description.map(Value::String)),
        ]);
        let response = set(&target, json!({"create": {"new": calendar}})).await?;
        Ok(Json(Changed {
            id: raw::created(&response, "new")?,
        }))
    }

    /// Renames a calendar or changes its color or description.
    #[tool(annotations(
        read_only_hint = false,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = false
    ))]
    async fn update_calendar(
        &self,
        Parameters(args): Parameters<UpdateCalendarArgs>,
    ) -> Result<Json<Changed>, ErrorData> {
        let target = resolve(self, args.account.as_deref())?;
        let patch = raw::fields([
            ("name", args.name.map(Value::String)),
            ("color", args.color.map(Value::String)),
            ("description", args.description.map(Value::String)),
        ]);
        let response = set(&target, json!({"update": {&args.id: patch}})).await?;
        raw::updated(&response, &args.id)?;
        Ok(Json(Changed { id: args.id }))
    }

    /// Deletes a calendar.
    #[tool(annotations(
        read_only_hint = false,
        destructive_hint = true,
        idempotent_hint = true,
        open_world_hint = false
    ))]
    async fn delete_calendar(
        &self,
        Parameters(args): Parameters<DeleteCalendarArgs>,
    ) -> Result<Json<Changed>, ErrorData> {
        let target = resolve(self, args.account.as_deref())?;
        let response = set(
            &target,
            json!({"destroy": [&args.id], "onDestroyRemoveEvents": args.remove_events}),
        )
        .await?;
        raw::destroyed(&response, &args.id)?;
        Ok(Json(Changed { id: args.id }))
    }
}

/// Picks the account for a calendar tool.
pub fn resolve<'server>(
    server: &'server JmapServer,
    selector: Option<&str>,
) -> Result<Target<'server>, ErrorData> {
    account::resolve(server.connections(), selector, Capability::Calendars)
}

/// Calls `Calendar/set` with the given arguments.
async fn set(target: &Target<'_>, arguments: Value) -> Result<Value, ErrorData> {
    let Value::Object(map) = arguments else {
        return Ok(Value::Null);
    };
    raw::call(target, USING, "Calendar/set", map).await
}
