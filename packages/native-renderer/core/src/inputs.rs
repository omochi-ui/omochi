use chrono::{DateTime, FixedOffset, NaiveDate, NaiveDateTime, NaiveTime};
use serde_json::Value;
use std::collections::HashSet;

/// Split a Basic date, time or datetime. An absent part is empty. The
/// catalog permits a space or lower-case t as well as upper-case T.
pub fn split_input_datetime(value: &str) -> (&str, &str) {
    value
        .split_once(['T', 't', ' '])
        .filter(|(date, _)| date.len() == 10)
        .unwrap_or_else(|| {
            if value.contains(':') {
                ("", value)
            } else {
                (value, "")
            }
        })
}

/// Parse an ISO datetime with an explicit UTC offset and preserve its wall time.
pub fn parse_zoned_datetime(value: &str) -> Option<DateTime<chrono::FixedOffset>> {
    if let Ok(dt) = DateTime::parse_from_rfc3339(value) {
        return Some(dt);
    }
    // RFC 3339 requires seconds, while ISO 8601 also allows minute precision.
    let (date, time) = split_input_datetime(value);
    let (minutes, zone) = time.split_at_checked(5)?;
    if !zone.starts_with(['Z', 'z', '+', '-']) {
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
    let (ymd, hms) = split_input_datetime(s);
    let ymd = if ymd.is_empty() { "1970-01-01" } else { ymd };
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

fn daily(value: &str) -> bool {
    let (date, time) = split_input_datetime(value);
    date.is_empty() && !time.is_empty()
}

/// Return the exceeded bound in the editor's offset. A time-only limit
/// recurs on the selected day, including when zone conversion crosses midnight.
pub fn exceeded_datetime_limit<'a>(
    value: &str,
    min: &'a str,
    max: &'a str,
) -> Option<(&'a str, DateTime<FixedOffset>)> {
    let selected = if daily(value) {
        parse_zoned_datetime(&format!("1970-01-01T{value}"))
    } else {
        parse_zoned_datetime(value)
    }
    .or_else(|| Some(parse_input_datetime(value)?.and_utc().fixed_offset()))?;
    let limit = |raw: &str| {
        if raw.is_empty() {
            return None;
        }
        let offset = selected.offset();
        if !daily(raw) {
            return Some(parse_input_datetime(raw)?.and_utc().with_timezone(offset));
        }
        let time = match parse_zoned_datetime(&format!("1970-01-01T{raw}")) {
            Some(bound) => bound.with_timezone(offset).time(),
            None => parse_input_datetime(raw)?.time(),
        };
        selected
            .date_naive()
            .and_time(time)
            .and_local_timezone(*offset)
            .single()
    };
    let lower = limit(min);
    let upper = limit(max);
    // Two daily limits can straddle midnight. The gap is the only
    // invalid interval, and pickers clamp to its closer endpoint.
    if let (Some(start), Some(end)) = (lower, upper)
        && start > end
        && daily(min)
        && daily(max)
    {
        if selected <= end || selected >= start {
            return None;
        }
        return Some(if start - selected < selected - end {
            (min, start)
        } else {
            (max, end)
        });
    }
    lower
        .filter(|&start| selected < start)
        .map(|v| (min, v))
        .or_else(|| upper.filter(|&end| selected > end).map(|v| (max, v)))
}

/// Accept intermediate text while typing a number. Only a finite number
/// or an explicit clear may be sent by an action.
pub fn number_input_text(text: &str) -> bool {
    let finite = |s: &str| s.parse::<f64>().is_ok_and(f64::is_finite);
    matches!(text, "" | "-" | "+" | "." | "-." | "+.")
        || finite(text)
        || text
            .strip_suffix(['+', '-'])
            .unwrap_or(text)
            .strip_suffix(['e', 'E'])
            .is_some_and(finite)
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
    let position = slider_position(min, max, selected);
    let tick = (position * steps).round();
    // A tick can be an exact decimal even when the spacing repeats, e.g.
    // halfway across 0.1..0.5 in six steps. Divide only after multiplying
    // by the tick, then round once when converting back to a number.
    const MAX_EXACT: f64 = 9_007_199_254_740_991.;
    let mut scale = 1.;
    for _ in 0..=15 {
        let lo = (min * scale).round();
        let hi = (max * scale).round();
        if steps > MAX_EXACT || lo.abs() + hi.abs() > MAX_EXACT {
            break;
        }
        if lo / scale == min && hi / scale == max {
            // Each factor uses at most 53 bits, so their product fits i128.
            let numerator = (hi - lo) as i128 * tick as i128;
            let divisor = steps as i128;
            if numerator % divisor == 0 {
                return Some(Value::from((lo + (numerator / divisor) as f64) / scale));
            }
        }
        scale *= 10.;
    }
    let span = max - min;
    let step = span / steps;
    // Use the tick number when the interval is exact. A round trip through
    // 29 / 100 * 100, for example, falls just below an inclusive minimum.
    if tick > 0. && tick < steps && step.is_finite() && step.mul_add(steps, -span) == 0. {
        return Some(Value::from(step.mul_add(tick, min).clamp(min, max)));
    }
    Some(Value::from(slider_value(min, max, tick / steps)))
}

/// Convert a finite value to a position along a slider with ordered bounds.
pub fn slider_position(min: f64, max: f64, value: f64) -> f64 {
    if max <= min || value <= min {
        return 0.;
    }
    if value >= max {
        return 1.;
    }
    // Both endpoints can be finite even when their difference overflows.
    let scale = if (max - min).is_finite() { 1. } else { 0.5 };
    (value * scale - min * scale) / (max * scale - min * scale)
}

/// Interpolate a slider position without losing the exact end values.
pub fn slider_value(min: f64, max: f64, fraction: f64) -> f64 {
    if fraction <= 0. || max <= min {
        min
    } else if fraction >= 1. {
        max
    } else if min < 0. && max > 0. {
        min * (1. - fraction) + max * fraction
    } else {
        (min + fraction * (max - min)).clamp(min, max)
    }
}

fn choice_options(props: &Value) -> HashSet<&str> {
    props["options"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|opt| opt["value"].as_str())
        .collect()
}

/// A stale choice still blocks submission. On the next user selection
/// carry forward only options in the full catalog, including filtered ones.
pub fn current_choices(props: &Value) -> Vec<Value> {
    let allowed = choice_options(props);
    props["value"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|v| v.as_str().is_some_and(|s| allowed.contains(s)))
        .cloned()
        .collect()
}

pub fn normalize(kind: &str, props: &Value, value: Value) -> Result<Value, String> {
    let invalid = || format!("value is outside the allowed {kind} input");
    let valid = match kind {
        "TextField" => value.is_string(),
        "CheckBox" => value.is_boolean(),
        "Slider" => return slider_edit(props, value).ok_or_else(invalid),
        "ChoicePicker" => value.as_array().is_some_and(|selected| {
            (props["variant"] == "multipleSelection" || selected.len() <= 1) && {
                let options = choice_options(props);
                let mut seen = HashSet::new();
                selected.iter().all(|v| {
                    v.as_str()
                        .is_some_and(|s| options.contains(s) && seen.insert(s))
                })
            }
        }),
        "DateTimeInput" => value.as_str().is_some_and(|s| {
            s.is_empty()
                || parse_input_datetime(s).is_some_and(|_| {
                    let day = props["enableDate"] == true;
                    let time = props["enableTime"] == true;
                    let (date, clock) = split_input_datetime(s);
                    let matches = match (day, time) {
                        (true, true) => !date.is_empty() && !clock.is_empty(),
                        (true, false) => clock.is_empty(),
                        (false, true) => date.is_empty(),
                        _ => true,
                    };
                    matches
                        && exceeded_datetime_limit(
                            s,
                            props["min"].as_str().unwrap_or(""),
                            props["max"].as_str().unwrap_or(""),
                        )
                        .is_none()
                })
        }),
        _ => false,
    };
    valid.then_some(value).ok_or_else(invalid)
}

pub fn constrained(kind: &str, props: &Value) -> bool {
    matches!(kind, "ChoicePicker" | "DateTimeInput" | "Slider")
        || (kind == "TextField" && props["variant"] == "number")
}

pub fn accepts(kind: &str, props: &Value, current: &Value) -> bool {
    // Keep the text buffer editable, but never submit a partial number.
    if kind == "TextField" && props["variant"] == "number" {
        return current == "" || crate::expressions::number(current).is_some();
    }
    normalize(kind, props, current.clone())
        .is_ok_and(|v| omochi_ui::data_path::json_equal(&v, current))
}
