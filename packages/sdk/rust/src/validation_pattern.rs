// Preserve Unicode literals and ranges. Restrict only the shorthand
// escapes to their Web Core definitions, including inside a class.
pub fn web_pattern(token: &str, expand_classes: bool) -> std::borrow::Cow<'_, str> {
    use regex::Regex;
    use std::sync::LazyLock;
    static ESCAPE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\\.|\[|\]|~").unwrap());
    let mut in_class = false;
    ESCAPE.replace_all(token, |m: &regex::Captures<'_>| match &m[0] {
        "[" | "]" => {
            in_class = &m[0] == "[";
            m[0].to_owned()
        }
        "~" if in_class => r"\x7e".to_owned(),
        r"\b" if in_class => r"\x08".to_owned(),
        escape if !expand_classes => escape.to_owned(),
        r"\w" => "[A-Za-z0-9_]".to_owned(),
        r"\W" => "[^A-Za-z0-9_]".to_owned(),
        r"\d" => "[0-9]".to_owned(),
        r"\D" => "[^0-9]".to_owned(),
        r"\s" => {
            r"[\x09-\x0d \xa0\u1680\u2000-\u200a\u2028-\u2029\u202f\u205f\u3000\ufeff]".to_owned()
        }
        r"\S" => {
            r"[^\x09-\x0d \xa0\u1680\u2000-\u200a\u2028-\u2029\u202f\u205f\u3000\ufeff]".to_owned()
        }
        escape => escape.to_owned(),
    })
}

pub(crate) fn valid_pattern(pattern: &str) -> bool {
    use regex::Regex;
    use std::sync::LazyLock;
    static ESCAPES: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?s)\\(?:u[0-9a-fA-F]{4}|x[0-9a-fA-F]{2}|(.))|\[\^?|\]|&&|---?").unwrap()
    });
    static ATOMS: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\\.|\[(?:\\.|[^\]\\])*\]").unwrap());
    static TOKENS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?s)\(\?[:=!]?|(?:[*+?]|\{([0-9]+)(,[0-9]*)?\})\??|.").unwrap()
    });
    if pattern.chars().count() > 256
        || ATOMS
            .find_iter(pattern)
            .any(|m| matches!(m.as_str(), "[]" | "[^]"))
    {
        return false;
    }
    let mut class_start = None;
    let mut in_class = false;
    for token in ESCAPES.captures_iter(pattern) {
        match &token[0] {
            "[" | "[^" if in_class => return false,
            "[" | "[^" => {
                in_class = true;
                class_start = token.get(0).map(|m| m.end());
            }
            "]" if !in_class => return false,
            "]" => in_class = false,
            "&&" | "---" if in_class => return false,
            "--" if in_class && token.get(0).map(|m| m.start()) != class_start => return false,
            escape
                if escape.starts_with(r"\u")
                    && u16::from_str_radix(&escape[2..], 16)
                        .is_ok_and(|cp| (0xd800..=0xdfff).contains(&cp)) =>
            {
                return false;
            }
            _ => {
                if token.get(1).map(|m| m.as_str()).is_some_and(|escape| {
                    !r"bBdDfnrsStvwW^$\.*+?()[]{}|/".contains(escape)
                        && !(escape == "-" && in_class)
                }) {
                    return false;
                }
            }
        }
    }
    // Escaped literals and character classes cannot introduce quantifiers.
    let syntax = ATOMS.replace_all(pattern, "x");
    // Propagate unbounded repeats through every enclosing group.
    let mut groups = vec![false];
    let (mut closed, mut quantified) = (false, false);
    for captures in TOKENS.captures_iter(&syntax) {
        let token = &captures[0];
        let repeat = token.starts_with(['*', '+', '?', '{']);
        match token {
            "(?" | "{" | "}" => return false,
            ")" => {
                if groups.len() == 1 {
                    return false;
                }
                closed = groups.pop().unwrap();
                *groups.last_mut().unwrap() |= closed;
            }
            _ if token.starts_with('(') => groups.push(false),
            _ if repeat => {
                if quantified {
                    return false;
                }
                let max = if token.starts_with('?') {
                    Some(1)
                } else if let Some(min) = captures.get(1) {
                    let Ok(min) = min.as_str().parse::<u16>() else {
                        return false;
                    };
                    match captures.get(2).map(|m| m.as_str()) {
                        None => Some(min),
                        Some(",") => None,
                        Some(bounds) => {
                            let Ok(max) = bounds[1..].parse::<u16>() else {
                                return false;
                            };
                            Some(max)
                        }
                    }
                } else {
                    None
                };
                if closed && max.is_none_or(|n| n > 1) {
                    return false;
                }
                *groups.last_mut().unwrap() |= max.is_none();
            }
            _ => {}
        }
        if token != ")" {
            closed = false;
        }
        quantified = repeat;
    }
    if groups.len() != 1 {
        return false;
    }
    // Parse the syntax without expanding counted repeats into a matcher.
    // Keep \d, \s and \w intact here so the parser rejects them as range
    // endpoints. Expanding them into nested classes would hide invalid ranges.
    // Rust has no lookahead operator. Only individual atoms are compiled below.
    regex_syntax::Parser::new()
        .parse(
            &web_pattern(pattern, false)
                .replace("(?=", "(?:")
                .replace("(?!", "(?:"),
        )
        .is_ok()
        && safe_repeats(pattern)
}
// As in the other SDKs, use interval boundaries as representatives. Only
// single character atoms are ever matched, never the entire user pattern.
fn safe_repeats(pattern: &str) -> bool {
    use regex::Regex;
    use std::{collections::BTreeSet, sync::LazyLock};
    static TOKENS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?s)\\(?:u[0-9a-fA-F]{4}|x[0-9a-fA-F]{2}|.)|\[(?:\\.|[^\]\\])*\]|\(\?[:!=]|(?:[+*?]|\{[0-9]+(?:,[0-9]*)?\})\??|.").unwrap()
    });
    static HEX: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\\(?:u[0-9a-fA-F]{4}|x[0-9a-fA-F]{2})").unwrap());
    // Non-ASCII boundaries of ECMAScript whitespace, including U+FEFF.
    let mut points: BTreeSet<char> = (0..=128)
        .chain([
            0xa0, 0xa1, 0x1680, 0x1681, 0x2000, 0x200b, 0x2028, 0x202a, 0x202f, 0x2030, 0x205f,
            0x2060, 0x3000, 0x3001, 0xfeff, 0xff00,
        ])
        .filter_map(char::from_u32)
        .collect();
    fn web_atom(token: &str) -> Option<Regex> {
        if token == "." {
            return Regex::new(r"[^\n\r\u2028\u2029]").ok();
        }
        Regex::new(&web_pattern(token, true)).ok()
    }
    for n in pattern.chars().map(u32::from).chain(
        HEX.find_iter(pattern)
            .filter_map(|m| u32::from_str_radix(&m.as_str()[2..], 16).ok()),
    ) {
        points.extend([n, n + 1].into_iter().filter_map(char::from_u32));
    }
    #[derive(Default)]
    struct Summary {
        first: BTreeSet<char>,
        chars: BTreeSet<char>,
        empty: bool,
        ambiguous: bool,
        repeated: bool,
    }
    fn group(
        tokens: &mut std::iter::Peekable<impl Iterator<Item = impl AsRef<str>>>,
        points: &BTreeSet<char>,
    ) -> Option<Summary> {
        let mut result = Summary::default();
        let mut terms = 0;
        let mut nested_alternatives = false;
        loop {
            let mut nullable = true;
            let mut branch = BTreeSet::new();
            let mut previous = BTreeSet::new();
            while tokens
                .peek()
                .is_some_and(|t| !matches!(t.as_ref(), ")" | "|"))
            {
                terms += 1;
                let item = tokens.next()?;
                let t = item.as_ref();
                let atom = if t.starts_with('(') {
                    let nested = group(tokens, points)?;
                    tokens.next()?;
                    if matches!(t, "(?=" | "(?!") {
                        continue;
                    }
                    nested
                } else {
                    if matches!(t, "^" | "$" | r"\b" | r"\B") {
                        continue;
                    }
                    let re = web_atom(t)?;
                    let chars: BTreeSet<_> = points
                        .iter()
                        .copied()
                        .filter(|c| re.is_match(c.encode_utf8(&mut [0; 4])))
                        .collect();
                    Summary {
                        first: chars.clone(),
                        chars,
                        ..Default::default()
                    }
                };
                let quantifier = tokens.next_if(|q| q.as_ref().starts_with(['+', '*', '?', '{']));
                let q = quantifier.as_ref().map(AsRef::as_ref).unwrap_or("");
                nested_alternatives = q.is_empty() && atom.ambiguous;
                let unbounded = (q.is_empty() && atom.repeated)
                    || q.starts_with(['+', '*'])
                    || q.contains(",}");
                result.repeated = unbounded;
                if unbounded && (atom.ambiguous || !previous.is_disjoint(&atom.chars)) {
                    return None;
                }
                let bounds = q
                    .strip_prefix('{')
                    .and_then(|s| s.trim_end_matches('?').strip_suffix('}'))
                    .map(|s| s.split_once(',').unwrap_or((s, s)));
                let from_zero = bounds.is_some_and(|(lower, _)| lower.parse::<u32>() == Ok(0));
                let empty_range =
                    from_zero && bounds.is_some_and(|(_, upper)| upper.parse::<u32>() == Ok(0));
                let optional = atom.empty || q.starts_with(['*', '?']) || from_zero;
                if !optional {
                    previous.clear()
                }
                if unbounded {
                    previous.extend(&atom.chars)
                }
                if !empty_range {
                    if nullable {
                        branch.extend(atom.first)
                    }
                    result.chars.extend(atom.chars);
                }
                nullable &= optional;
            }
            result.ambiguous |= !result.first.is_disjoint(&branch);
            result.first.extend(branch);
            result.empty |= nullable;
            if tokens.next_if(|t| t.as_ref() == "|").is_none() {
                break;
            }
            terms += 2;
        }
        result.repeated &= terms == 1;
        result.ambiguous |= terms == 1 && nested_alternatives;
        Some(result)
    }
    group(
        &mut TOKENS.find_iter(pattern).map(|m| m.as_str()).peekable(),
        &points,
    )
    .is_some()
}
