use chrono::{DateTime, NaiveDate, NaiveDateTime, NaiveTime};
use serde_json::Value;
use std::collections::HashSet;

/// Normalize an ISO catalog date, time or datetime for range comparisons.
pub fn parse_input_datetime(s: &str) -> Option<NaiveDateTime> {
    if let Ok(t) = DateTime::parse_from_rfc3339(s) {
        return Some(t.naive_utc());
    }
    if let Ok(t) = s.parse::<NaiveDateTime>() {
        return Some(t);
    }
    let (ymd, hms) = s.split_once('T').unwrap_or(("1970-01-01", s));
    if let Ok(t) = NaiveTime::parse_from_str(hms, "%H:%M").or_else(|_| hms.parse()) {
        return Some(NaiveDate::parse_from_str(ymd, "%Y-%m-%d").ok()?.and_time(t));
    }
    if let Ok(t) = DateTime::parse_from_rfc3339(&format!("1970-01-01T{s}")) {
        return Some(t.naive_utc());
    }
    NaiveDate::parse_from_str(s, "%Y-%m-%d")
        .ok()?
        .and_hms_opt(0, 0, 0)
}

pub fn validate(kind: &str, props: &Value, value: &Value) -> Result<(), String> {
    let valid = match kind {
        "TextField" => value.is_string(),
        "CheckBox" => value.is_boolean(),
        "Slider" => value.as_f64().is_some_and(|n| {
            n >= props["min"].as_f64().unwrap_or(0.0)
                && props["max"].as_f64().is_some_and(|max| n <= max)
        }),
        "ChoicePicker" => value.as_array().is_some_and(|selected| {
            (props["variant"] == "multipleSelection" || selected.len() <= 1) && {
                let options: HashSet<_> = props["options"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|opt| opt["value"].as_str())
                    .collect();
                let mut seen = HashSet::new();
                selected.iter().all(|v| {
                    v.as_str()
                        .is_some_and(|s| options.contains(s) && seen.insert(s))
                })
            }
        }),
        "DateTimeInput" => value.as_str().is_some_and(|s| {
            s.is_empty()
                || parse_input_datetime(s).is_some_and(|v| {
                    let day = props["enableDate"] == true;
                    let time = props["enableTime"] == true;
                    let matches = match (day, time) {
                        (true, true) => s.contains('T'),
                        (true, false) => !s.contains(['T', ':']),
                        (false, true) => !s.contains('T') && s.contains(':'),
                        _ => true,
                    };
                    matches
                        && props["min"]
                            .as_str()
                            .and_then(parse_input_datetime)
                            .is_none_or(|min| v >= min)
                        && props["max"]
                            .as_str()
                            .and_then(parse_input_datetime)
                            .is_none_or(|max| v <= max)
                })
        }),
        _ => false,
    };
    if valid {
        Ok(())
    } else {
        Err(format!("value is outside the allowed {kind} input"))
    }
}
