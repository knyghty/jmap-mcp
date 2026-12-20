//! Tools that search, read, create, change and delete calendar events.

use crate::{
    account::Target,
    error, jscalendar,
    server::JmapServer,
    tools::{
        calendar::{self, Changed, USING},
        raw,
    },
};
use chrono::DateTime;
use rmcp::{
    ErrorData,
    handler::server::wrapper::{Json, Parameters},
    tool, tool_router,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

/// Most events one search returns.
const MAX_EVENTS: u64 = 200;

/// Arguments of `create_event`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateEventArgs {
    /// Account selector from `list_accounts`. Omit it to use the primary account.
    pub account: Option<String>,
    /// Calendar ID from `list_calendars`. Omit it to use the default calendar.
    pub calendar_id: Option<String>,
    /// `JSCalendar` `Event` object, such as `{"title": "Standup", "start": "2026-03-02T09:00:00",
    /// "timeZone": "Europe/Amsterdam", "duration": "PT15M", "recurrenceRule": {"frequency": "weekly"}}`.
    /// `start` is a local time; give the zone in `timeZone`.
    pub event: Map<String, Value>,
}

/// Arguments of `delete_event`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeleteEventArgs {
    /// Account selector from `list_accounts`. Omit it to use the primary account.
    pub account: Option<String>,
    /// Event ID.
    pub id: String,
    /// Start of one occurrence, as a local time such as `2026-03-09T09:00:00`. Give it to delete
    /// only that occurrence of a repeating event.
    pub recurrence_id: Option<String>,
}

/// Arguments of `get_event`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GetEventArgs {
    /// Account selector from `list_accounts`. Omit it to use the primary account.
    pub account: Option<String>,
    /// Event ID.
    pub id: String,
}

/// Events, as `JSCalendar` objects.
#[derive(Debug, Serialize, JsonSchema)]
pub struct EventList {
    /// Events as the server describes them.
    pub events: Vec<Value>,
}

/// Arguments of `search_events`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SearchEventsArgs {
    /// Account selector from `list_accounts`. Omit it to use the primary account.
    pub account: Option<String>,
    /// Only events that end after this UTC time, such as `2026-03-01T00:00:00Z`.
    pub after: Option<String>,
    /// Only events that start before this UTC time.
    pub before: Option<String>,
    /// Only events in this calendar.
    pub calendar_id: Option<String>,
    /// Return each occurrence of a repeating event between `after` and `before` as its own event.
    #[serde(default)]
    pub expand: bool,
    /// Only events that contain this text.
    pub text: Option<String>,
}

/// Arguments of `update_event`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateEventArgs {
    /// Account selector from `list_accounts`. Omit it to use the primary account.
    pub account: Option<String>,
    /// Event ID.
    pub id: String,
    /// `JSCalendar` properties to set, such as `{"title": "Retro"}`. Keys may be JSON pointers,
    /// such as `"locations/main/name"`. A `null` value removes the property.
    pub patch: Map<String, Value>,
    /// Start of one occurrence, as a local time such as `2026-03-09T09:00:00`. Give it to change
    /// only that occurrence of a repeating event. Omit it to change the whole series.
    pub recurrence_id: Option<String>,
}

#[tool_router(router = event_router, vis = "pub")]
impl JmapServer {
    /// Searches events by time range, calendar and text. With `expand`, repeating events come
    /// back as single occurrences.
    #[tool(annotations(
        read_only_hint = true,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = false
    ))]
    async fn search_events(
        &self,
        Parameters(args): Parameters<SearchEventsArgs>,
    ) -> Result<Json<EventList>, ErrorData> {
        if args.expand && (args.after.is_none() || args.before.is_none()) {
            return Err(error::invalid("expand needs both after and before"));
        }
        let target = calendar::resolve(self, args.account.as_deref())?;
        let filter = raw::fields([
            ("inCalendar", args.calendar_id.map(Value::String)),
            ("after", args.after.as_deref().map(utc_local).transpose()?),
            ("before", args.before.as_deref().map(utc_local).transpose()?),
            ("text", args.text.map(Value::String)),
        ]);
        let query = raw::fields([
            ("filter", Some(Value::Object(filter))),
            ("expandRecurrences", Some(Value::Bool(args.expand))),
            ("limit", Some(json!(MAX_EVENTS))),
        ]);
        let found = raw::call(&target, USING, "CalendarEvent/query", query).await?;
        let ids = found.get("ids").cloned().unwrap_or_else(|| json!([]));
        let events = get(&target, ids).await?;
        Ok(Json(EventList { events }))
    }

    /// Returns one event, or one occurrence of a repeating event, as a `JSCalendar` object.
    #[tool(annotations(
        read_only_hint = true,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = false
    ))]
    async fn get_event(
        &self,
        Parameters(args): Parameters<GetEventArgs>,
    ) -> Result<Json<EventList>, ErrorData> {
        let target = calendar::resolve(self, args.account.as_deref())?;
        let events = get(&target, json!([args.id])).await?;
        if events.is_empty() {
            return Err(error::invalid(format!("no event has the ID {}", args.id)));
        }
        Ok(Json(EventList { events }))
    }

    /// Creates an event. It sends no invitations.
    #[tool(annotations(
        read_only_hint = false,
        destructive_hint = false,
        idempotent_hint = false,
        open_world_hint = false
    ))]
    async fn create_event(
        &self,
        Parameters(mut args): Parameters<CreateEventArgs>,
    ) -> Result<Json<Changed>, ErrorData> {
        jscalendar::normalize(&mut args.event).map_err(error::invalid)?;
        let target = calendar::resolve(self, args.account.as_deref())?;
        if !args.event.contains_key("calendarIds") {
            let calendar_id = match args.calendar_id {
                Some(id) => id,
                None => default_calendar(&target).await?,
            };
            args.event
                .insert("calendarIds".to_owned(), json!({ calendar_id: true }));
        }
        args.event
            .entry("@type")
            .or_insert_with(|| Value::String("Event".to_owned()));
        args.event.entry("version").or_insert_with(|| json!("2.0"));
        let response = set(&target, json!({"create": {"new": args.event}})).await?;
        Ok(Json(Changed {
            id: raw::created(&response, "new")?,
        }))
    }

    /// Changes an event, or one occurrence of a repeating event. It sends no invitations.
    #[tool(annotations(
        read_only_hint = false,
        destructive_hint = false,
        idempotent_hint = true,
        open_world_hint = false
    ))]
    async fn update_event(
        &self,
        Parameters(mut args): Parameters<UpdateEventArgs>,
    ) -> Result<Json<Changed>, ErrorData> {
        jscalendar::normalize(&mut args.patch).map_err(error::invalid)?;
        let target = calendar::resolve(self, args.account.as_deref())?;
        let patch = match &args.recurrence_id {
            Some(occurrence) => overrides(&target, &args.id, occurrence, args.patch).await?,
            None => args.patch,
        };
        let response = set(&target, json!({"update": {&args.id: patch}})).await?;
        raw::updated(&response, &args.id)?;
        Ok(Json(Changed { id: args.id }))
    }

    /// Deletes an event, or one occurrence of a repeating event. It sends no cancellations.
    #[tool(annotations(
        read_only_hint = false,
        destructive_hint = true,
        idempotent_hint = true,
        open_world_hint = false
    ))]
    async fn delete_event(
        &self,
        Parameters(args): Parameters<DeleteEventArgs>,
    ) -> Result<Json<Changed>, ErrorData> {
        let target = calendar::resolve(self, args.account.as_deref())?;
        if let Some(occurrence) = &args.recurrence_id {
            let excluded = raw::fields([("excluded", Some(Value::Bool(true)))]);
            let patch = overrides(&target, &args.id, occurrence, excluded).await?;
            let response = set(&target, json!({"update": {&args.id: patch}})).await?;
            raw::updated(&response, &args.id)?;
        } else {
            let response = set(&target, json!({"destroy": [&args.id]})).await?;
            raw::destroyed(&response, &args.id)?;
        }
        Ok(Json(Changed { id: args.id }))
    }
}

/// Returns the ID of the default calendar, or of the first one.
async fn default_calendar(target: &Target<'_>) -> Result<String, ErrorData> {
    let response = raw::call(target, USING, "Calendar/get", Map::new()).await?;
    let calendars = response
        .get("list")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    calendars
        .iter()
        .find(|found| found.get("isDefault") == Some(&Value::Bool(true)))
        .or_else(|| calendars.first())
        .and_then(|found| found.get("id"))
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| error::invalid("the account has no calendar; call create_calendar"))
}

/// Returns a patch that merges changes into the override of one occurrence.
///
/// A patch cannot point into an override that does not exist yet, so this rewrites the whole
/// `recurrenceOverrides` map.
async fn overrides(
    target: &Target<'_>,
    id: &str,
    occurrence: &str,
    changes: Map<String, Value>,
) -> Result<Map<String, Value>, ErrorData> {
    let event = get(target, json!([id]))
        .await?
        .into_iter()
        .next()
        .ok_or_else(|| error::invalid(format!("no event has the ID {id}")))?;
    let mut all = match event.get("recurrenceOverrides") {
        Some(Value::Object(existing)) => existing.clone(),
        _ => Map::new(),
    };
    let entry = all
        .entry(occurrence)
        .or_insert_with(|| Value::Object(Map::new()));
    if let Value::Object(fields) = entry {
        fields.extend(changes);
    } else {
        *entry = Value::Object(changes);
    }
    Ok(raw::fields([(
        "recurrenceOverrides",
        Some(Value::Object(all)),
    )]))
}

/// Fetches events by ID.
pub async fn get(target: &Target<'_>, ids: Value) -> Result<Vec<Value>, ErrorData> {
    let response = raw::call(
        target,
        USING,
        "CalendarEvent/get",
        raw::fields([("ids", Some(ids))]),
    )
    .await?;
    Ok(response
        .get("list")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default())
}

/// Calls `CalendarEvent/set` with the given arguments. It never sends scheduling messages.
async fn set(target: &Target<'_>, arguments: Value) -> Result<Value, ErrorData> {
    let Value::Object(mut map) = arguments else {
        return Ok(Value::Null);
    };
    map.insert("sendSchedulingMessages".to_owned(), Value::Bool(false));
    raw::call(target, USING, "CalendarEvent/set", map).await
}

/// Turns a UTC time into the `LocalDateTime` that `CalendarEvent/query` reads in `Etc/UTC`.
///
/// # Errors
///
/// Fails if the time is not RFC 3339.
fn utc_local(time: &str) -> Result<Value, ErrorData> {
    DateTime::parse_from_rfc3339(time)
        .map(|parsed| json!(parsed.naive_utc().format("%Y-%m-%dT%H:%M:%S").to_string()))
        .map_err(|failure| {
            error::invalid(format!(
                "{time} is not a UTC time such as 2026-03-01T00:00:00Z: {failure}"
            ))
        })
}
