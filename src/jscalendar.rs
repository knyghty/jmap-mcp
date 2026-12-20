//! Checks and rewrites `JSCalendar` objects before they reach the server.

use serde_json::{Map, Value};

/// Rewrites an event or patch for a server that follows `JSCalendar` 2.0.
///
/// RFC 8984 has a plural `recurrenceRules` list, which `JSCalendar` 2.0 replaces with one
/// `recurrenceRule`. A server that follows 2.0 keeps the plural form as an unknown property,
/// so the event silently stops repeating. One plural rule becomes the singular form.
///
/// # Errors
///
/// Fails on more than one rule, on excluded rules, on both forms at once, and on a start time
/// with a UTC offset.
pub fn normalize(event: &mut Map<String, Value>) -> Result<(), String> {
    if let Some(rules) = event.remove("recurrenceRules") {
        if event.contains_key("recurrenceRule") {
            return Err("give recurrenceRule or recurrenceRules, not both".to_owned());
        }
        let single = match rules {
            Value::Null => Value::Null,
            Value::Array(mut list) => match list.len() {
                0 => Value::Null,
                1 => list.remove(0),
                _ => return Err("the server stores one recurrence rule per event".to_owned()),
            },
            rule @ (Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Object(_)) => {
                rule
            }
        };
        event.insert("recurrenceRule".to_owned(), single);
    }
    let excluded = event
        .get("excludedRecurrenceRules")
        .is_some_and(|rules| rules.as_array().is_none_or(|list| !list.is_empty()));
    if excluded {
        return Err(
            "excludedRecurrenceRules is not supported; exclude occurrences instead".to_owned(),
        );
    }
    if let Some(start) = event.get("start").and_then(Value::as_str)
        && !is_local(start)
    {
        return Err(format!(
            "start {start} has a UTC offset; give a local time such as 2026-03-01T09:00:00 with timeZone"
        ));
    }
    Ok(())
}

/// Returns whether a time is a `JSCalendar` local date-time, which has no offset.
fn is_local(time: &str) -> bool {
    time.len() == 19
        && time.char_indices().all(|(index, character)| match index {
            4 | 7 => character == '-',
            10 => character == 'T',
            13 | 16 => character == ':',
            _ => character.is_ascii_digit(),
        })
}

#[cfg(test)]
mod tests {
    use super::normalize;
    use serde_json::{Map, Value, json};

    fn object(value: Value) -> Map<String, Value> {
        let Value::Object(map) = value else {
            return Map::new();
        };
        map
    }

    #[test]
    fn one_plural_rule_becomes_singular() {
        let mut event = object(json!({"recurrenceRules": [{"frequency": "weekly"}]}));
        assert_eq!(normalize(&mut event), Ok(()));
        assert_eq!(
            Value::Object(event),
            json!({"recurrenceRule": {"frequency": "weekly"}})
        );
    }

    #[test]
    fn clearing_the_plural_clears_the_singular() {
        let mut patch = object(json!({"recurrenceRules": null}));
        assert_eq!(normalize(&mut patch), Ok(()));
        assert_eq!(Value::Object(patch), json!({"recurrenceRule": null}));
    }

    #[test]
    fn rules_are_never_dropped() {
        for value in [
            json!({"recurrenceRules": [{"frequency": "weekly"}, {"frequency": "daily"}]}),
            json!({"recurrenceRules": [{}], "recurrenceRule": {}}),
            json!({"excludedRecurrenceRules": [{"frequency": "weekly"}]}),
        ] {
            assert!(normalize(&mut object(value)).is_err());
        }
    }

    #[test]
    fn start_must_be_local() {
        for start in [
            "2026-03-01T09:00:00Z",
            "2026-03-01T09:00:00+01:00",
            "2026-03-01",
        ] {
            assert!(normalize(&mut object(json!({"start": start}))).is_err());
        }
        assert_eq!(
            normalize(&mut object(json!({"start": "2026-03-01T09:00:00"}))),
            Ok(())
        );
    }
}
