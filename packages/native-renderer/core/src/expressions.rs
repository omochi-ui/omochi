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

pub(super) fn absolute(scope: &str, path: &str) -> String {
    if path == "/" {
        String::new()
    } else if path.starts_with('/') {
        path.into()
    } else if path.is_empty() {
        scope.into()
    } else {
        format!("{scope}/{path}")
    }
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
pub(super) fn matches_pattern(pattern: &str, value: &str) -> bool {
    Regex::new(pattern)
        .ok()
        .is_some_and(|re| re.is_match(value).unwrap_or(false))
}

pub(super) struct Context<'a> {
    pub model: Option<&'a Value>,
    pub scope: &'a str,
    pub settings: &'a Settings,
}
impl Context<'_> {
    pub fn lookup(&self, path: &str) -> Option<&Value> {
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
                .map(|(k, v)| Some((literal_key(k), self.eval(v)?)))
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
                // A missing required argument is itself a negative validation result.
                if name == "required" {
                    let value = self.resolve(&v["args"]["value"], depth + 1);
                    return Some(json!(value.is_some_and(|v| !(v.is_null()
                        || v.as_str() == Some("")
                        || v.as_array().is_some_and(Vec::is_empty)))));
                }
                let args = self.resolve(m.get("args")?, depth + 1)?;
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
        let in_range = |x: f64| {
            x.is_finite()
                && a["min"].as_f64().is_none_or(|min| x >= min)
                && a["max"].as_f64().is_none_or(|max| x <= max)
        };
        match name {
            "regex" => Some(json!(matches_pattern(a["pattern"].as_str()?, v.as_str()?))),
            "length" => Some(json!(in_range(v.as_str()?.chars().count() as f64))),
            "numeric" => Some(json!(
                v.as_f64()
                    .or_else(|| v.as_str()?.trim().parse().ok())
                    .is_some_and(in_range)
            )),
            "email" => {
                static EMAIL: LazyLock<Regex> =
                    LazyLock::new(|| Regex::new(r"^[^\s@]+@[^\s@]+\.[^\s@]+$").unwrap());
                Some(json!(EMAIL.is_match(v.as_str()?).ok()?))
            }
            "not" => Some(json!(!v.as_bool()?)),
            "and" | "or" => {
                let values = a["values"].as_array()?;
                let values = values
                    .iter()
                    .map(Value::as_bool)
                    .collect::<Option<Vec<_>>>()?;
                Some(json!(if name == "and" {
                    values.iter().all(|v| *v)
                } else {
                    values.iter().any(|v| *v)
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
            if let Some(value) = self.resolve(&expr, depth + 1) {
                match value {
                    Value::String(s) => result += &s,
                    Value::Null => {}
                    other => result += &other.to_string(),
                }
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
