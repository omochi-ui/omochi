use super::Settings;
use fancy_regex::Regex;
use serde_json::{Map, Value, json};
use std::sync::LazyLock;
use url::Url;

fn literal_key(key: &str) -> String {
    if key.starts_with("@@") || matches!(key, "@path" | "@call") {
        key[1..].to_owned()
    } else {
        key.to_owned()
    }
}

pub(super) fn map_rows(rows: &Map<String, Value>) -> impl Iterator<Item = (usize, String)> + '_ {
    rows.keys()
        .filter(|key| !key.is_empty())
        .enumerate()
        .map(|(i, key)| (i, key.replace('~', "~0").replace('/', "~1")))
}

pub(super) fn absolute(scope: &str, path: &str) -> String {
    // Only a bare dot means the current scope. "./" names its "." child.
    if matches!(path, "" | ".") {
        return scope.into();
    }
    // Use the same 1.0 pointer as snapshot writes. Split before unescaping
    // so that an encoded slash remains part of its key.
    let mut result = if path.starts_with('/') {
        String::new()
    } else {
        scope.to_owned()
    };
    for segment in path.split('/').filter(|s| !s.is_empty()) {
        result.push('/');
        if segment.contains('~') {
            // A bare tilde is a literal, just like its encoded spelling.
            let decoded = segment.replace("~1", "/").replace("~0", "~");
            result.push_str(&decoded.replace('~', "~0").replace('/', "~1"));
        } else {
            result.push_str(segment);
        }
    }
    result
}

pub(super) fn resolve_url(raw: &str, base: Option<&Url>, media: bool) -> Option<String> {
    let raw = raw.trim_matches(|c: char| c.is_whitespace() || c.is_control());
    if raw.is_empty() {
        return None;
    }
    let (scheme, rest) = raw.split_once(':').unwrap_or(("", raw));
    if media && scheme.eq_ignore_ascii_case("data") {
        return Some(raw.into());
    }
    if raw.contains(['\t', '\n', '\r', '\\']) || raw.starts_with("//") {
        return None;
    }
    let url = if scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http") {
        if !rest.starts_with("//") || rest[2..].starts_with('/') {
            return None;
        }
        Url::parse(raw).ok()?
    } else {
        let base = base?;
        let url = base.join(raw).ok()?;
        if url.origin() != base.origin() {
            return None;
        }
        url
    };
    (matches!(url.scheme(), "http" | "https") && url.host().is_some()).then(|| url.into())
}

fn matches_pattern(pattern: &str, value: &str) -> Result<bool, &'static str> {
    // Web Core 0.18 limits matches to 4096 code points even when a
    // declaration permits a larger counted repeat.
    const MAX_CODE_POINTS: usize = 4096;
    if value.chars().nth(MAX_CODE_POINTS).is_some() {
        return Err("Value exceeds the maximum length for pattern matching.");
    }
    // Normalize character classes with the same rules as the SDK. Only
    // the matcher needs word-boundary lookarounds and bounded repetitions.
    static TOKEN: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\\.|\[\^?--|\[|\]|\.|\{[0-9]+,[0-9]+\}").unwrap());
    let mut in_class = false;
    let pattern = TOKEN.replace_all(pattern, |m: &fancy_regex::Captures<'_, str>| {
        // Expanding .{1,32768} in the regex compiler exceeds its memory
        // budget. Optional repetitions beyond the input limit cannot
        // consume any more characters. Keep required repetitions intact.
        if !in_class && m[0].starts_with('{') {
            let (lo, hi) = m[0][1..m[0].len() - 1].split_once(',').unwrap();
            if lo.parse::<usize>().is_ok_and(|n| n <= MAX_CODE_POINTS)
                && hi.parse::<usize>().is_ok_and(|n| n > MAX_CODE_POINTS)
            {
                return format!("{{{lo},{MAX_CODE_POINTS}}}");
            }
        }
        match &m[0] {
            // Rust reserves -- for set subtraction. A leading hyphen in
            // the shared catalog may instead begin a range, such as --0.
            "[" | "[--" | "[^--" => {
                in_class = true;
                match &m[0] {
                    "[--" => r"[\x2d-",
                    "[^--" => r"[^\x2d-",
                    _ => "[",
                }
            }
            "]" => {
                in_class = false;
                "]"
            }
            "." if !in_class => r"[^\r\n\u2028\u2029]",
            r"\b" if !in_class => {
                r"(?:(?<=[a-zA-Z0-9_])(?![a-zA-Z0-9_])|(?<![a-zA-Z0-9_])(?=[a-zA-Z0-9_]))"
            }
            r"\B" if !in_class => {
                r"(?:(?<=[a-zA-Z0-9_])(?=[a-zA-Z0-9_])|(?<![a-zA-Z0-9_])(?![a-zA-Z0-9_]))"
            }
            escape => escape,
        }
        .to_owned()
    });
    Regex::new(&omochi_ui::web_pattern(&pattern, true))
        .map_err(|_| "Invalid validation pattern.")?
        .is_match(value)
        .map_err(|_| "Validation pattern evaluation failed.")
}

#[test]
fn web_regex_shorthands_preserve_literals_and_escaped_backslashes() {
    assert!(matches_pattern(r"^[\w\d]+日本\D\W\s\S$", "a_0日本５é\u{feff}\u{85}").unwrap());
    assert!(!matches_pattern(r"^[\w\d]+$", "é５").unwrap());
    assert!(matches_pattern(r"^\\d$", r"\d").unwrap());
    assert!(matches_pattern(r"^[\b]$", "\x08").unwrap());
    assert_eq!(
        matches_pattern("(", "ABC日本"),
        Err("Invalid validation pattern.")
    );
    for pattern in ["^[a~b]$", "^[a~~b]$"] {
        assert!(matches_pattern(pattern, "~").unwrap());
        assert!(!matches_pattern(pattern, "x").unwrap());
    }
    for pattern in [r"^[.]$", r"^\.$"] {
        assert!(matches_pattern(pattern, ".").unwrap());
        assert!(!matches_pattern(pattern, "x").unwrap());
    }
    assert!(matches_pattern(r"^.{1,32768}$", &"日".repeat(4096)).unwrap());
    assert_eq!(
        matches_pattern(r"^.{1,32768}$", &"日".repeat(4097)),
        Err("Value exceeds the maximum length for pattern matching.")
    );
}

// Number-variant text fields still write strings. Preserve the model value
// and coerce only at a numeric argument.
pub(super) fn number(value: &Value) -> Option<f64> {
    value
        .as_f64()
        .or_else(|| value.as_str()?.trim().parse().ok())
        .filter(|n| n.is_finite())
}

// Apply DynamicBoolean coercion only after resolving expressions, so a
// missing binding still fails the expression, even inside "or".
pub(super) fn boolean(value: &Value) -> bool {
    match value {
        Value::Bool(flag) => *flag,
        Value::String(text) => text.eq_ignore_ascii_case("true"),
        Value::Number(n) => n.as_f64().is_some_and(|n| n != 0.0),
        _ => value["valid"].as_bool().unwrap_or(false),
    }
}

fn validation(valid: bool, message: &str) -> Value {
    if valid {
        json!({"valid": true})
    } else {
        json!({"valid": false, "message": message})
    }
}

fn bounds(value: f64, args: &Value, subject: &str) -> Value {
    if let Some(min) = number(&args["min"]).filter(|&min| value < min) {
        validation(false, &format!("Minimum {subject} is {min}."))
    } else if let Some(max) = number(&args["max"]).filter(|&max| value > max) {
        validation(false, &format!("Maximum {subject} is {max}."))
    } else {
        json!({"valid":true})
    }
}

pub(super) struct Context<'a> {
    pub index: Option<usize>,
    pub reads: Option<&'a std::cell::RefCell<std::collections::HashSet<String>>>,
    pub model: Option<&'a Value>,
    pub scope: &'a str,
    pub settings: &'a Settings,
}
impl Context<'_> {
    pub fn lookup(&self, path: &str) -> Option<&Value> {
        if let Some(reads) = self.reads {
            reads.borrow_mut().insert(path.to_owned());
        }
        if path.is_empty() || path == "/" {
            self.model
        } else {
            self.model?.pointer(path)
        }
    }
    pub fn fields(&self, v: &Value) -> Option<Value> {
        Some(Value::Object(
            v.as_object()?
                .iter()
                .map(|(k, v)| Some((k.clone(), self.eval(v)?)))
                .collect::<Option<_>>()?,
        ))
    }
    // Unresolved labels in one tab or option must not suppress its siblings.
    pub fn property(&self, v: &Value) -> Value {
        match v {
            Value::Object(m) if !m.contains_key("call") && !m.contains_key("path") => {
                Value::Object(
                    m.iter()
                        .map(|(k, v)| (k.clone(), self.property(v)))
                        .collect(),
                )
            }
            Value::Array(values) => Value::Array(values.iter().map(|v| self.property(v)).collect()),
            expr => self.eval(expr).unwrap_or_default(),
        }
    }
    pub fn eval(&self, value: &Value) -> Option<Value> {
        self.resolve(value, 0)
    }
    pub fn check(&self, condition: &Value) -> Value {
        // A required field can be uninitialized when the form first renders.
        // Only a check may turn that missing binding into a validation message.
        self.eval(condition).unwrap_or_else(|| {
            if condition["call"] == "required" && condition["args"]["value"].get("path").is_some() {
                validation(false, "This field is required.")
            } else {
                Value::Null
            }
        })
    }
    fn resolve(&self, v: &Value, depth: usize) -> Option<Value> {
        if depth >= 80 {
            return None;
        }
        match v {
            Value::Array(a) => Some(Value::Array(
                a.iter()
                    .map(|v| self.resolve(v, depth + 1))
                    .collect::<Option<_>>()?,
            )),
            Value::Object(m) if m.contains_key("path") => self
                .lookup(&absolute(self.scope, m["path"].as_str()?))
                .cloned(),
            Value::Object(m) if m.contains_key("call") => {
                let name = m["call"].as_str()?;
                if name == "@index" {
                    let index = self.index?;
                    let Some(offset) = v["args"].get("offset") else {
                        return Some(json!(index));
                    };
                    let value = index as f64 + number(&self.resolve(offset, depth + 1)?)?;
                    if value.fract() == 0.0 && value.abs() <= 9_007_199_254_740_991.0 {
                        return Some(json!(value as i64));
                    }
                    return value.is_finite().then(|| json!(value));
                }
                let mut args = self.resolve(m.get("args")?, depth + 1)?;
                // Coerce only DynamicString slots, after resolving their
                // values. In particular length accepts strings or arrays.
                let strings: &[&str] = match name {
                    "regex" | "email" | "formatString" => &["value"],
                    "formatDate" => &["format"],
                    "formatCurrency" => &["currency"],
                    "pluralize" => &["zero", "one", "two", "few", "many", "other"],
                    _ => &[],
                };
                for key in strings {
                    if let Some(value) = args.get_mut(*key)
                        && !value.is_string()
                        && let Some(text) = crate::text::dynamic_string(value)
                    {
                        *value = Value::String(text.into_owned());
                    }
                }
                self.call(name, &args, depth + 1)
            }
            Value::Object(m) => Some(Value::Object(
                m.iter()
                    .map(|(k, v)| Some((literal_key(k), self.resolve(v, depth + 1)?)))
                    .collect::<Option<_>>()?,
            )),
            _ => Some(v.clone()),
        }
    }
    fn call(&self, name: &str, a: &Value, depth: usize) -> Option<Value> {
        let v = &a["value"];
        match name {
            // Only successfully evaluated arguments can yield a validation
            // result. Missing bindings and failed calls propagate from resolve.
            "required" => Some(validation(
                !(v.is_null() || v.as_str() == Some("") || v.as_array().is_some_and(Vec::is_empty)),
                "This field is required.",
            )),
            "regex" => Some(match matches_pattern(a["pattern"].as_str()?, v.as_str()?) {
                Ok(valid) => validation(valid, "Value does not match required pattern."),
                Err(message) => validation(false, message),
            }),
            "length" => {
                let count = match v {
                    Value::String(text) => text.encode_utf16().count(),
                    Value::Array(values) => values.len(),
                    _ => return None,
                };
                Some(bounds(count as f64, a, "length"))
            }
            "numeric" => Some(match number(v) {
                Some(x) => bounds(x, a, "value"),
                _ => validation(false, "Value must be a valid number."),
            }),
            "email" => {
                static EMAIL: LazyLock<Regex> = LazyLock::new(|| {
                    Regex::new(r"^[a-zA-Z0-9._%+-]+@[a-zA-Z0-9.-]+\.[a-zA-Z]{2,}$").unwrap()
                });
                Some(if EMAIL.is_match(v.as_str()?).ok()? {
                    json!({"valid":true})
                } else {
                    json!({"valid":false, "code":"INVALID_EMAIL", "severity":"error",
                        "message":"Please enter a valid email address (e.g. user@example.com)."})
                })
            }
            "not" => Some(json!(!boolean(v))),
            "and" | "or" => {
                let values = a["values"].as_array()?;
                Some(json!(if name == "and" {
                    values.iter().all(boolean)
                } else {
                    values.iter().any(boolean)
                }))
            }
            "formatString" => self.interpolate(v.as_str()?, depth).map(Value::String),
            "formatDate" | "formatNumber" | "formatCurrency" | "pluralize" => {
                crate::intl::format(name, a, &self.settings.locale).map(Value::String)
            }
            "omochiNull" => Some(Value::Null),
            "omochiMergeObjects" | "omochiObjectFromEntries" => {
                let mut map = Map::new();
                if let Some(entries) = a["entries"].as_array() {
                    for entry in entries {
                        if entry.as_array()?.len() != 2
                            || map
                                .insert(entry[0].as_str()?.into(), entry[1].clone())
                                .is_some()
                        {
                            return None;
                        }
                    }
                } else {
                    for object in a["objects"].as_array()? {
                        for (k, v) in object.as_object()? {
                            if map.insert(k.clone(), v.clone()).is_some() {
                                return None;
                            }
                        }
                    }
                }
                Some(Value::Object(map))
            }
            _ => None,
        }
    }
    fn interpolate(&self, mut text: &str, depth: usize) -> Option<String> {
        let mut result = String::new();
        while let Some(i) = text.find("${") {
            if text[..i].ends_with('\\') {
                result.push_str(&text[..i - 1]);
                result.push_str("${");
                text = &text[i + 2..];
                continue;
            }
            result.push_str(&text[..i]);
            let mut parser = Parser(&text[i + 2..]);
            let expr = parser.expression(depth + 1)?;
            parser.consume('}')?;
            if let Some(value) = self.resolve(&expr, depth + 1)
                && let Some(text) = crate::text::dynamic_string(&value)
            {
                result += &text;
            }
            if result.len() > 1024 * 1024 {
                return None;
            }
            text = parser.0;
        }
        result += text;
        Some(result)
    }
}
struct Parser<'a>(&'a str);
impl Parser<'_> {
    fn peek(&mut self) -> Option<char> {
        self.0 = self.0.trim_start();
        self.0.chars().next()
    }
    fn consume(&mut self, ch: char) -> Option<()> {
        self.peek()?;
        self.0 = self.0.strip_prefix(ch)?;
        Some(())
    }
    fn token(&mut self) -> Option<String> {
        self.peek()?;
        let end = self
            .0
            .find(|c: char| c.is_whitespace() || "(),:}".contains(c))
            .unwrap_or(self.0.len());
        let token = self.0[..end].to_owned();
        self.0 = &self.0[end..];
        (!token.is_empty()).then_some(token)
    }
    fn expression(&mut self, depth: usize) -> Option<Value> {
        if depth >= 80 {
            return None;
        }
        let ch = self.peek()?;
        if self.0.starts_with("${") {
            self.0 = &self.0[2..];
            let value = self.expression(depth + 1)?;
            self.consume('}')?;
            return Some(value);
        }
        if ch == '\'' || ch == '"' {
            self.consume(ch)?;
            let mut value = String::new();
            let mut chars = self.0.char_indices();
            while let Some((i, c)) = chars.next() {
                if c == ch {
                    self.0 = &self.0[i + c.len_utf8()..];
                    return Some(json!(value));
                }
                if c == '\\' {
                    let (_, escaped) = chars.next()?;
                    value.push(match escaped {
                        'n' => '\n',
                        't' => '\t',
                        'r' => '\r',
                        x => x,
                    });
                } else {
                    value.push(c);
                }
            }
            return None;
        }
        let t = self.token()?;
        if self.peek() == Some('(') {
            self.consume('(')?;
            let mut args = Map::new();
            if self.peek() != Some(')') {
                loop {
                    let k = self.token()?;
                    self.consume(':')?;
                    if args.insert(k, self.expression(depth + 1)?).is_some() {
                        return None;
                    }
                    if self.peek() != Some(',') {
                        break;
                    }
                    self.consume(',')?;
                }
            }
            self.consume(')')?;
            Some(json!({"call":t,"args":args}))
        } else {
            Some(serde_json::from_str(&t).unwrap_or_else(|_| json!({"path":t})))
        }
    }
}
