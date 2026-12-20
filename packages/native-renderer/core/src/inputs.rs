use chrono::{DateTime, NaiveDate, NaiveDateTime, NaiveTime};
use serde_json::Value;
use std::collections::HashSet;

/// Parse an ISO datetime with an explicit UTC offset and preserve its wall time.
pub fn parse_zoned_datetime(value: &str) -> Option<DateTime<chrono::FixedOffset>> {
    if let Ok(dt) = DateTime::parse_from_rfc3339(value) {
        return Some(dt);
    }
    // RFC 3339 requires seconds, while ISO 8601 also allows minute precision.
    let (date, time) = value.split_once('T')?;
    let (minutes, zone) = time.split_at_checked(5)?;
    if !zone.starts_with(['Z', '+', '-']) {
        return None;
    }
    DateTime::parse_from_rfc3339(&format!("{date}T{minutes}:00{zone}")).ok()
}

/// Normalize an ISO catalog date, time or datetime for range comparisons.
pub fn parse_input_datetime(s: &str) -> Option<NaiveDateTime> {
    if let Some(t) = parse_zoned_datetime(s) {
        return Some(t.naive_utc());
    }
    if let Ok(t) = s.parse::<NaiveDateTime>() {
        return Some(t);
    }
    let (ymd, hms) = s.split_once('T').unwrap_or(("1970-01-01", s));
    if let Ok(t) = NaiveTime::parse_from_str(hms, "%H:%M").or_else(|_| hms.parse()) {
        return Some(NaiveDate::parse_from_str(ymd, "%Y-%m-%d").ok()?.and_time(t));
    }
    if let Some(t) = parse_zoned_datetime(&format!("1970-01-01T{s}")) {
        return Some(t.naive_utc());
    }
    NaiveDate::parse_from_str(s, "%Y-%m-%d")
        .ok()?
        .and_hms_opt(0, 0, 0)
}

// Apply the same grid to local and bound edits from every host, including
// direct C ABI calls. A server-supplied value remains intact until edited.
fn slider_edit(props: &Value, value: Value) -> Option<Value> {
    let min = props["min"].as_f64().unwrap_or(0.);
    let max = props["max"].as_f64()?;
    let selected = value.as_f64()?;
    if !(min..=max).contains(&selected) {
        return None;
    }
    let Some(steps) = props["steps"].as_f64() else {
        return Some(value);
    };
    if selected == min || selected == max {
        return Some(value);
    }
    let range = max - min;
    let position = if range.is_finite() {
        (selected - min) / range
    } else {
        // Both endpoints can be finite even when their difference overflows.
        (selected * 0.5 - min * 0.5) / (max * 0.5 - min * 0.5)
    };
    let fraction = (position * steps).round() / steps;
    let snapped = if min < 0. && max > 0. {
        min * (1. - fraction) + max * fraction
    } else if fraction == 1. {
        max
    } else {
        min + fraction * range
    };
    Some(Value::from(snapped.clamp(min, max)))
}

pub fn normalize(kind: &str, props: &Value, value: Value) -> Result<Value, String> {
    let invalid = || format!("value is outside the allowed {kind} input");
    let valid = match kind {
        "TextField" => value.is_string(),
        "CheckBox" => value.is_boolean(),
        "Slider" => return slider_edit(props, value).ok_or_else(invalid),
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
    valid.then_some(value).ok_or_else(invalid)
}
