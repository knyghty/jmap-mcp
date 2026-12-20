//! Helpers for JMAP methods that the typed client does not know.

use crate::{account::Target, error};
use rmcp::ErrorData;
use serde_json::{Map, Value};

/// Calls a method on the target's account.
pub async fn call(
    target: &Target<'_>,
    using: &[&str],
    method: &str,
    mut arguments: Map<String, Value>,
) -> Result<Value, ErrorData> {
    arguments.insert(
        "accountId".to_owned(),
        Value::String(target.account_id.clone()),
    );
    target
        .connection
        .call(using, method, Value::Object(arguments))
        .await
        .map_err(|failure| error::invalid(format!("{failure:#}")))
}

/// Returns the ID of the object that a `/set` call created under `key`, or the server's reason.
pub fn created(response: &Value, key: &str) -> Result<String, ErrorData> {
    response
        .get("created")
        .and_then(|created| created.get(key))
        .and_then(|object| object.get("id"))
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| refusal(response, "notCreated", key))
}

/// Checks that a `/set` call destroyed the object, or returns the server's reason.
pub fn destroyed(response: &Value, id: &str) -> Result<(), ErrorData> {
    let done = response
        .get("destroyed")
        .and_then(Value::as_array)
        .is_some_and(|ids| ids.iter().any(|found| found == id));
    if done {
        Ok(())
    } else {
        Err(refusal(response, "notDestroyed", id))
    }
}

/// Builds a JSON object from the fields that have a value.
pub fn fields<const N: usize>(pairs: [(&str, Option<Value>); N]) -> Map<String, Value> {
    pairs
        .into_iter()
        .filter_map(|(key, value)| value.map(|given| (key.to_owned(), given)))
        .collect()
}

/// Checks that a `/set` call updated the object, or returns the server's reason.
pub fn updated(response: &Value, id: &str) -> Result<(), ErrorData> {
    if response
        .get("updated")
        .is_some_and(|updated| updated.get(id).is_some())
    {
        Ok(())
    } else {
        Err(refusal(response, "notUpdated", id))
    }
}

/// Describes why the server refused to change an object.
fn refusal(response: &Value, field: &str, key: &str) -> ErrorData {
    let reason = response
        .get(field)
        .and_then(|refused| refused.get(key))
        .map_or_else(|| "no reason given".to_owned(), Value::to_string);
    error::invalid(format!("the server refused {key}: {reason}"))
}

#[cfg(test)]
mod tests {
    use super::{created, destroyed, fields, updated};
    use serde_json::json;

    #[test]
    fn set_results_name_the_reason() {
        let response = json!({
            "created": {"new": {"id": "a"}},
            "updated": {"b": null},
            "destroyed": ["c"],
            "notDestroyed": {"d": {"type": "notFound"}},
        });
        assert_eq!(created(&response, "new").ok().as_deref(), Some("a"));
        assert_eq!(updated(&response, "b").ok(), Some(()));
        assert_eq!(destroyed(&response, "c").ok(), Some(()));
        let refused = destroyed(&response, "d")
            .err()
            .map(|failure| failure.message);
        assert!(refused.is_some_and(|message| message.contains("notFound")));
    }

    #[test]
    fn fields_skip_missing_values() {
        let map = fields([("name", Some(json!("Work"))), ("color", None)]);
        assert_eq!(serde_json::Value::Object(map), json!({"name": "Work"}));
    }
}
