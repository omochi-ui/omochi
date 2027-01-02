use serde_json::Value;
use std::collections::HashSet;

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

fn slider_range(props: &Value, value: &Value) -> Option<(f64, f64, f64)> {
    let min = props["min"].as_f64().unwrap_or(0.);
    let max = props["max"].as_f64()?;
    let selected = value.as_f64()?;
    (min..=max)
        .contains(&selected)
        .then_some((min, max, selected))
}

// Apply the same grid to local and bound edits from every host, including
// direct C ABI calls. A server-supplied value remains intact until edited.
fn slider_edit(props: &Value, value: Value) -> Option<Value> {
    let (min, max, selected) = slider_range(props, &value)?;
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
    let mut allowed = choice_options(props);
    props["value"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|v| v.as_str().is_some_and(|s| allowed.remove(s)))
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
        "DateTimeInput" => value
            .as_str()
            .is_some_and(|s| crate::datetime::accepts(props, s)),
        _ => false,
    };
    valid.then_some(value).ok_or_else(invalid)
}

pub fn constrained(kind: &str, props: &Value) -> bool {
    matches!(kind, "ChoicePicker" | "DateTimeInput" | "Slider")
        || (kind == "TextField" && props["variant"] == "number")
}

pub fn accepts(kind: &str, props: &Value, current: Option<&Value>) -> bool {
    // Presence is a separate required check on the form.
    let Some(current) = current.filter(|v| !v.is_null()) else {
        return true;
    };
    if kind == "Slider" {
        // Compare to the same tick offered by the editor without changing
        // the submitted value. Bound rounding error by the tick spacing.
        let Some((min, max, selected)) = slider_range(props, current) else {
            return false;
        };
        let Some(steps) = props["steps"].as_f64() else {
            return true;
        };
        // Web and Flutter can produce the binary interpolation of a
        // decimal tick. Both representations identify the same selection.
        let index = (slider_position(min, max, selected) * steps).round();
        if index > 0. && index < steps && selected == min + (index / steps) * (max - min) {
            return true;
        }
        return slider_edit(props, current.clone())
            .and_then(|v| v.as_f64())
            .is_some_and(|tick| {
                if tick == min || tick == max {
                    return tick == selected;
                }
                let tolerance =
                    (8. * f64::EPSILON * min.abs().max(max.abs())).min((max - min) / steps * 1e-6);
                (tick - selected).abs() <= tolerance
            });
    }
    // Keep the text buffer editable, but never submit a partial number.
    if kind == "TextField" && props["variant"] == "number" {
        let complete = current.as_str().is_none_or(|text| {
            let mantissa = text.split(['e', 'E']).next().unwrap_or_default();
            !text.starts_with('+') && text.trim() == text && !mantissa.ends_with('.')
        });
        return current == "" || complete && crate::expressions::number(current).is_some();
    }
    normalize(kind, props, current.clone())
        .is_ok_and(|v| omochi_ui::data_path::json_equal(&v, current))
}
