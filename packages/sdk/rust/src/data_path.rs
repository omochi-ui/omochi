//! Validate patch paths before SDK snapshot code can allocate sparse arrays.
#[doc(hidden)]
pub use crate::snapshot::overlay_model;
use serde_json::Value;
use std::io;

/// Validate data-model path depth, decoded keys and combined numeric indices.
///
/// Call before materializing a patch from an untrusted stream.
// Keep these bounds aligned with `crates/protocol/src/data_path.rs` and the browser
// data-path validator so untrusted downstream frames have the same allocation limit.
pub fn validate(message: &Value) -> io::Result<()> {
    let Some(path) = message.pointer("/updateDataModel/path") else {
        return Ok(());
    };
    let invalid = |reason| io::Error::new(io::ErrorKind::InvalidData, reason);
    let path = path
        .as_str()
        .ok_or_else(|| invalid("data model path must be a string"))?;
    let modern = message["version"] == "1.0";
    // Limit the wire string before discarding empty 1.0 pointer segments.
    if modern && path.len() > 8192 {
        return Err(invalid("data model path too long"));
    }
    let max_depth = if modern { 127 } else { 128 };
    let mut depth = 0;
    let mut indices = 0u64;
    for segment in path.split('/') {
        if modern && segment.is_empty() {
            continue;
        }
        depth += 1;
        if depth > max_depth {
            return Err(invalid("data model path too deep"));
        }
        let segment = segment.replace("~1", "/").replace("~0", "~");
        if modern && segment.len() > 1024 {
            return Err(invalid("data model path segment too long"));
        }
        if matches!(segment.as_str(), "__proto__" | "constructor" | "prototype") {
            return Err(invalid("unsafe data model path"));
        }
        if !modern && !segment.is_empty() && segment.bytes().all(|byte| byte.is_ascii_digit()) {
            indices = indices.saturating_add(segment.parse::<u64>().unwrap_or(u64::MAX));
            if indices > 100_000 {
                return Err(invalid("data model array indices exceed allocation budget"));
            }
        }
    }
    Ok(())
}

// Fingerprint records using the browser JSON number representation.
#[doc(hidden)]
pub fn normalize_json_numbers(value: &mut Value) {
    match value {
        Value::Number(n) => {
            let f = n.as_f64().unwrap();
            if f.fract() == 0.0 {
                if let Some(integer) = serde_json::Number::from_i128(f as i128) {
                    *n = integer;
                } else if let Some(number) = serde_json::Number::from_f64(f) {
                    *n = number;
                }
            }
        }
        Value::Object(map) => map.values_mut().for_each(normalize_json_numbers),
        Value::Array(array) => array.iter_mut().for_each(normalize_json_numbers),
        _ => {}
    }
}

// Compare an integer and float without rounding a large integer through f64.
#[doc(hidden)]
pub fn json_equal(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) if x.is_f64() != y.is_f64() => {
            let (f, n) = if x.is_f64() { (x, y) } else { (y, x) };
            let f = f.as_f64().unwrap();
            f.fract() == 0.0
                && f as i128
                    == n.as_i64()
                        .map(i128::from)
                        .unwrap_or_else(|| i128::from(n.as_u64().unwrap()))
        }
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len()
                && x.iter()
                    .all(|(k, v)| y.get(k).is_some_and(|w| json_equal(v, w)))
        }
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(v, w)| json_equal(v, w))
        }
        _ => a == b,
    }
}

#[doc(hidden)]
pub fn optional_equal(a: Option<&Value>, b: Option<&Value>) -> bool {
    match (a, b) {
        (Some(x), Some(y)) => json_equal(x, y),
        (None, None) => true,
        _ => false,
    }
}

// An array position, a map key and a scalar identify different owners.
#[doc(hidden)]
pub fn replaced_row_value(old: Option<&Value>, new: Option<&Value>) -> bool {
    let scalar = |v: &Value| !v.is_object() && !v.is_array();
    old.is_some_and(Value::is_array) != new.is_some_and(Value::is_array)
        || ((old.is_some_and(scalar) || new.is_some_and(scalar)) && !optional_equal(old, new))
}

// A new duplicate makes every matching anonymous row ambiguous. An "id"
// field identifies a record only if none of the rows acts as a map.
#[doc(hidden)]
pub fn ambiguous_rows(
    parent: &str,
    previous: Option<&Value>,
    next: Option<&Value>,
    mapped: impl Fn(&str) -> bool,
) -> std::collections::BTreeSet<String> {
    let mut ambiguous = std::collections::BTreeSet::new();
    let (Some(before), Some(rows)) = (
        previous.and_then(Value::as_array),
        next.and_then(Value::as_array),
    ) else {
        return ambiguous;
    };
    if rows.len() < 2 {
        return ambiguous;
    }
    let mut groups: std::collections::HashMap<Value, Vec<usize>> = std::collections::HashMap::new();
    for (i, row) in rows.iter().enumerate().filter(|(_, row)| row.is_object()) {
        let mut key = row.clone();
        normalize_json_numbers(&mut key);
        groups.entry(key).or_default().push(i);
    }
    for (value, indices) in groups {
        if indices.len() < 2
            || (value
                .get("id")
                .is_some_and(|id| id.is_string() || id.is_number())
                && !indices.iter().any(|i| mapped(&format!("{parent}/{i}"))))
        {
            continue;
        }
        if indices.iter().any(|&i| {
            !before.get(i).is_some_and(|old| {
                let mut prior = old.clone();
                normalize_json_numbers(&mut prior);
                prior == value
            })
        }) {
            ambiguous.extend(indices.into_iter().map(|i| format!("{parent}/{i}")));
        }
    }
    ambiguous
}

pub(crate) fn valid_binding_segment(part: &str) -> bool {
    part.len() <= 1024 && !matches!(part, "__proto__" | "constructor" | "prototype")
}

fn decoded_binding_parts(path: &str) -> io::Result<Vec<String>> {
    let parts: Vec<_> = path
        .split('/')
        .filter(|part| !part.is_empty())
        .take(128)
        .map(|part| part.replace("~1", "/").replace("~0", "~"))
        .collect();
    if parts.len() > 127 || parts.iter().any(|part| !valid_binding_segment(part)) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid data binding path",
        ));
    }
    Ok(parts)
}

pub(crate) fn check_binding_path(path: &str) -> io::Result<Vec<String>> {
    if path.len() > 8192 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid data binding path",
        ));
    }
    decoded_binding_parts(path)
}

/// Validate a binding after its row scope has been prepended.
pub fn validate_resolved(path: &str) -> io::Result<()> {
    resolved_v1_parts(path).map(|_| ())
}

pub(crate) fn resolved_v1_parts(path: &str) -> io::Result<Vec<String>> {
    if path.len() > 127 * (2 * 1024 + 1) || (!path.is_empty() && !path.starts_with('/')) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid resolved data binding path",
        ));
    }
    decoded_binding_parts(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn rejects_combined_sparse_expansion_before_applying_a_patch() {
        for path in [
            "/100001",
            "/60000/60000",
            "/9999999999999999999999999",
            "/constructor/x",
            "/x/__proto__",
            "/prototype",
        ] {
            assert!(
                validate(&json!({"updateDataModel":{"path":path}})).is_err(),
                "{path}"
            );
        }
        assert!(validate(&json!({"updateDataModel":{"path":"/x".repeat(128)}})).is_err());
        assert!(validate(&json!({"updateDataModel":{"path":42}})).is_err());
        for path in [
            "",
            "/",
            "/100000",
            "/50000/50000",
            "/names/0",
            "/a~1b/~0key",
        ] {
            validate(&json!({"updateDataModel":{"path":path}})).unwrap();
        }
        validate(&json!({"updateDataModel":{"value":{}}})).unwrap();
    }
    #[test]
    fn v1_counts_nonempty_segments_but_limits_the_original_path() {
        let check =
            |path: String| validate(&json!({"version":"1.0","updateDataModel":{"path":path}}));
        check(format!("{}x", "/".repeat(128))).unwrap();
        check("//x".repeat(64)).unwrap();
        check("//x".repeat(127)).unwrap();
        assert!(check("//x".repeat(128)).is_err());
        check("/".repeat(8192)).unwrap();
        assert!(check("/".repeat(8193)).is_err());
        check(format!("/{}", "é".repeat(512))).unwrap();
        assert!(check(format!("/{}", "é".repeat(513))).is_err());
        assert!(check("//constructor".into()).is_err());
    }
}
