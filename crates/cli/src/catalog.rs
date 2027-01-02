//! Native catalog bindings. Remote common-type references are symbolic, never fetched.
mod analysis;
use analysis::{Constraints, Type};
use anyhow::{Context, Result, bail};
use clap::Args;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

#[derive(Args)]
pub struct Options {
    /// Local catalog JSON. Use ASCII component identifiers. A2UI 1.0 reserves Surface.
    /// Set protocolVersion to 1.0 if present. Migrate v0.9 common types references first.
    /// Relative references use the enclosing local schema resource URI, including nested $id values.
    /// Component-level anyOf and oneOf are unsupported.
    /// Use uniform items or named properties for child IDs and expressions.
    /// Bindings cannot select conversions by prefixItems or patternProperties.
    #[arg(long)]
    pub catalog: PathBuf,
    #[arg(long)]
    pub name: Option<String>,
    /// Write TypeScript bindings; component property `key` is reserved for the node key.
    #[arg(long)]
    pub typescript: Option<PathBuf>,
    /// Write Python bindings preserving JSON keys; approximate allOf without intersections.
    /// Component property `key` is reserved for the Python builder's node key.
    #[arg(long)]
    pub python: Option<PathBuf>,
    /// Write Rust bindings that preserve the original JSON property names.
    #[arg(long)]
    pub rust: Option<PathBuf>,
    #[arg(long)]
    pub check: bool,
}
#[derive(Clone, Copy, PartialEq)]
enum Language {
    Ts,
    Py,
    Rs,
}
struct Property {
    name: String,
    kind: Type,
    string_enum: Option<Vec<Value>>,
    sites: Sites,
    required: bool,
}
struct Component {
    name: String,
    properties: Vec<Property>,
}
struct Model {
    id: String,
    name: String,
    hash: String,
    components: Vec<Component>,
}
fn quote(s: &str) -> String {
    serde_json::to_string(s).unwrap()
}
fn validate_component_name(name: &str, lang: Language) -> Result<()> {
    let language = match lang {
        Language::Ts => "TypeScript",
        Language::Py => "Python",
        Language::Rs => "Rust",
    };
    if name == "Surface" {
        bail!("component {name:?} is reserved by A2UI 1.0");
    }
    if !name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    {
        bail!(
            "component {name:?}: unsupported {language} component name. Use an ASCII letter or underscore followed by ASCII letters, digits or underscores"
        );
    }
    // Props is appended to every declaration, so keyword component names are
    // safe. Python still mangles leading __ references inside the UI class.
    if lang == Language::Py && name.starts_with("__") {
        bail!("component {name:?}: Python component names must not start with __");
    }
    // The generated struct would shadow the imported SDK trait.
    if lang == Language::Rs && name == "Component" {
        bail!(
            "component {name:?}: generated Rust type ComponentProps conflicts with the imported SDK trait"
        );
    }
    Ok(())
}
fn python_class_field(name: &str) -> bool {
    // Keep ordinary fields readable, but avoid keywords, name mangling and
    // Unicode identifier normalization changing the original JSON keys.
    name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !name.starts_with("__")
        && !matches!(
            name,
            "False"
                | "None"
                | "True"
                | "and"
                | "as"
                | "assert"
                | "async"
                | "await"
                | "break"
                | "class"
                | "continue"
                | "def"
                | "del"
                | "elif"
                | "else"
                | "except"
                | "finally"
                | "for"
                | "from"
                | "global"
                | "if"
                | "import"
                | "in"
                | "is"
                | "lambda"
                | "nonlocal"
                | "not"
                | "or"
                | "pass"
                | "raise"
                | "return"
                | "try"
                | "while"
                | "with"
                | "yield"
        )
}
fn identifier(s: &str) -> String {
    let re = regex::Regex::new(r"[^A-Za-z0-9]+(.)").unwrap();
    let s = re.replace_all(s, |captures: &regex::Captures<'_>| {
        captures[1].to_uppercase()
    });
    s.trim_start_matches(|c: char| !c.is_ascii_alphabetic() && c != '_')
        .to_owned()
}
fn snake(s: &str) -> String {
    let re = regex::Regex::new(r"([a-z0-9])([A-Z])").unwrap();
    let s = re.replace_all(s, "${1}_${2}");
    regex::Regex::new(r"[^A-Za-z0-9]+")
        .unwrap()
        .replace_all(&s, "_")
        .to_lowercase()
}
fn rust_field(name: &str) -> Result<String> {
    let field = snake(name);
    if field.is_empty() || field == "_" || field.starts_with(|c: char| c.is_ascii_digit()) {
        bail!("property {name:?} cannot be represented as a Rust field");
    }
    Ok(match field.as_str() {
        // These keywords cannot be raw identifiers.
        "self" | "super" | "crate" => format!("{field}_"),
        "as" | "async" | "await" | "break" | "const" | "continue" | "dyn" | "else" | "enum"
        | "extern" | "false" | "fn" | "for" | "if" | "impl" | "in" | "let" | "loop" | "match"
        | "mod" | "move" | "mut" | "pub" | "ref" | "return" | "static" | "struct" | "trait"
        | "true" | "type" | "unsafe" | "use" | "where" | "while" | "abstract" | "become"
        | "box" | "do" | "final" | "gen" | "macro" | "override" | "priv" | "try" | "typeof"
        | "unsized" | "virtual" | "yield" => format!("r#{field}"),
        _ => field,
    })
}
fn upper_first(s: &str) -> String {
    let mut chars = s.chars();
    chars
        .next()
        .map(|c| c.to_uppercase().collect::<String>() + chars.as_str())
        .unwrap_or_default()
}

const COMMON_1: &str = "https://a2ui.org/specification/v1_0/common_types.json";
const COMMON_09: &str = "https://a2ui.org/specification/v0_9/common_types.json";

fn common_name(reference: &str) -> Option<&str> {
    let (id, name) = reference.split_once("#/$defs/")?;
    (id == COMMON_1
        && (common_type(name).is_some() || matches!(name, "ComponentCommon" | "Checkable")))
    .then_some(name)
}

// Both resource indexing and reference expansion must ignore literal JSON
// (including default, examples and objects whose property names are keywords).
enum Schemas {
    Map,
    Array,
    Single,
    None,
}

fn schemas(key: &str, value: &Value) -> Schemas {
    match key {
        "components" | "$defs" | "definitions" | "properties" | "patternProperties"
        | "dependentSchemas" | "dependencies"
            if value.is_object() =>
        {
            Schemas::Map
        }
        "allOf" | "anyOf" | "oneOf" | "prefixItems" | "items" if value.is_array() => Schemas::Array,
        "items"
        | "additionalItems"
        | "additionalProperties"
        | "unevaluatedItems"
        | "unevaluatedProperties"
        | "contains"
        | "propertyNames"
        | "not"
        | "if"
        | "then"
        | "else"
        | "contentSchema" => Schemas::Single,
        _ => Schemas::None,
    }
}

// A symbolic catalog ID determines schema identity, not where vendored
// files live. Relative IDs move both bases, even without an on-disk schema.
#[derive(Clone)]
struct ResourceBase {
    id: String,
    local: url::Url,
}

impl ResourceBase {
    fn nested(&self, name: &str) -> Result<Self> {
        let name = name.trim_end_matches('#');
        if let Ok(uri) = url::Url::parse(name) {
            return Ok(Self {
                id: name.to_owned(),
                local: if uri.scheme() == "file" {
                    uri
                } else {
                    self.local.clone()
                },
            });
        }
        let local = self.local.join(name)?;
        let id = url::Url::parse(&self.id)
            .and_then(|base| base.join(name))
            .unwrap_or_else(|_| local.clone());
        Ok(Self {
            id: id.into(),
            local,
        })
    }
}

struct Resource<'a> {
    root: &'a Value,
    base: ResourceBase,
}

struct Document<'a> {
    parent: Option<&'a Document<'a>>,
    path: &'a Path,
    root_id: String,
    resources: BTreeMap<String, Resource<'a>>,
}

impl<'a> Document<'a> {
    fn new(path: &'a Path, root: &'a Value) -> Result<Self> {
        Self::index(path, root, None, None)
    }

    fn index(
        path: &'a Path,
        root: &'a Value,
        parent: Option<&'a Self>,
        retrieval_id: Option<String>,
    ) -> Result<Self> {
        // Without an absolute $id, relative resource names start at the
        // retrieval URI. Nested names can then retain their parent directory.
        let file = url::Url::from_file_path(std::path::absolute(path)?)
            .map_err(|_| anyhow::anyhow!("invalid catalog path: {}", path.display()))?;
        let base = ResourceBase {
            id: retrieval_id.unwrap_or_else(|| file.to_string()),
            local: file,
        }
        .nested(root["$id"].as_str().unwrap_or(""))?;
        let mut doc = Self {
            parent,
            path,
            root_id: base.id.clone(),
            resources: BTreeMap::from([(
                base.id.clone(),
                Resource {
                    root,
                    base: base.clone(),
                },
            )]),
        };
        let mut pending = vec![(root, base)];
        while let Some((schema, mut base)) = pending.pop() {
            let Some(object) = schema.as_object() else {
                continue;
            };
            if !std::ptr::eq(schema, root)
                && let Some(id) = schema["$id"].as_str()
            {
                base = base.nested(id)?;
                let resource = Resource {
                    root: schema,
                    base: base.clone(),
                };
                if doc.resources.insert(base.id.clone(), resource).is_some() {
                    bail!("duplicate schema resource: {}", base.id);
                }
            }
            let child = |value| (value, base.clone());
            for (key, value) in object {
                match schemas(key, value) {
                    Schemas::Map => pending.extend(value.as_object().unwrap().values().map(child)),
                    Schemas::Array => pending.extend(value.as_array().unwrap().iter().map(child)),
                    Schemas::Single => pending.push(child(value)),
                    Schemas::None => {}
                }
            }
        }
        Ok(doc)
    }

    // Vendored files can refer back to a resource bundled by a caller.
    fn owner(&self, id: &str) -> Option<&Self> {
        if self.resources.contains_key(id) {
            Some(self)
        } else {
            self.parent?.owner(id)
        }
    }

    // A pointer may enter a bundled resource and continue into one of its
    // children. Both nested refs and common-type roles use that inner scope.
    fn target(&self, mut id: String, fragment: &str) -> Result<(&Value, String, String)> {
        let mut value = self
            .resources
            .get(&id)
            .context("missing schema resource")?
            .root;
        let mut local = fragment;
        let mut rest = fragment;
        for token in fragment.split('/').skip(1) {
            let (step, tail) = rest.split_at(token.len() + 1);
            value = value
                .pointer(step)
                .with_context(|| format!("unresolved JSON Schema fragment: #{fragment}"))?;
            if let Some(name) = value["$id"].as_str() {
                let nested = self.resources[&id].base.nested(name)?.id;
                if self
                    .resources
                    .get(&nested)
                    .is_some_and(|root| std::ptr::eq(root.root, value))
                {
                    id = nested;
                    local = tail;
                }
            }
            rest = tail;
        }
        let identity = format!("{id}#{local}");
        Ok((value, id, identity))
    }

    fn resolve(
        &self,
        value: &Value,
        resource: &str,
        stack: &BTreeSet<(PathBuf, String)>,
        depth: usize,
    ) -> Result<Value> {
        if depth > 128 {
            bail!("schema reference nesting exceeds 128");
        }
        let Some(object) = value.as_object() else {
            return Ok(value.clone());
        };
        if let Some(reference) = value["$ref"].as_str() {
            let (file, fragment) = reference.split_once('#').unwrap_or((reference, ""));
            if !fragment.is_empty() && !fragment.starts_with('/') {
                bail!("unsupported JSON Schema fragment: #{fragment}");
            }
            // Siblings belong to the referring document, including relative refs.
            let mut siblings = object.clone();
            siblings.remove("$ref");
            let siblings = self.resolve(&Value::Object(siblings), resource, stack, depth + 1)?;
            let path;
            let external;
            let source;
            let base = &self
                .resources
                .get(resource)
                .context("missing schema resource")?
                .base;
            let id = if file.is_empty() {
                resource.to_owned()
            } else {
                base.nested(file)?.id
            };
            check_resource(&id)?;
            let (doc, id) = if let Some(owner) = self.owner(&id) {
                (owner, id)
            } else if common_name(reference).is_some() {
                return Ok(compose_reference(json!({"$ref": reference}), siblings));
            } else {
                let uri = base.local.join(file)?;
                if uri.scheme() != "file" {
                    bail!("unresolved schema reference {reference}");
                }
                if uri.has_host() {
                    bail!("non-local schema reference {reference}");
                }
                let local = uri
                    .to_file_path()
                    .map_err(|_| anyhow::anyhow!("invalid schema file URI: {uri}"))?;
                path = local
                    .canonicalize()
                    .with_context(|| format!("unresolved schema reference {reference}"))?;
                external = serde_json::from_slice::<Value>(&std::fs::read(&path)?)?;
                source = Document::index(&path, &external, Some(self), Some(id))?;
                (&source, source.root_id.to_owned())
            };
            let (resolved, id, identity) = doc.target(id, fragment)?;
            check_resource(&id)?;
            let mut target_stack = stack.clone();
            if !target_stack.insert((doc.path.to_path_buf(), identity.clone())) {
                bail!("circular schema reference: {reference}");
            }
            resolved
                .as_object()
                .context("schema reference must resolve to an object")?;
            if common_name(&identity).is_some() {
                return Ok(compose_reference(
                    json!({"$ref": identity}),
                    normalize_conjunction(siblings, known_type(resolved)),
                ));
            }
            let target = doc.resolve(resolved, &id, &target_stack, depth + 1)?;
            return Ok(compose_reference(target, siblings));
        }
        let nested = |schema: &Value, depth| {
            let id = schema["$id"]
                .as_str()
                .map(|id| self.resources[resource].base.nested(id).map(|r| r.id))
                .transpose()?;
            self.resolve(schema, id.as_deref().unwrap_or(resource), stack, depth)
        };
        let child = |schema: &Value| nested(schema, depth + 2);
        object
            .iter()
            .map(|(key, value)| {
                let result = match schemas(key, value) {
                    Schemas::Map => Value::Object(
                        value
                            .as_object()
                            .unwrap()
                            .iter()
                            .map(|(name, schema)| {
                                let resolved = child(schema)
                                    .map_err(|err| anyhow::anyhow!("{key}.{name}: {err:#}"))?;
                                Ok((name.clone(), resolved))
                            })
                            .collect::<Result<_>>()?,
                    ),
                    Schemas::Array => Value::Array(
                        value
                            .as_array()
                            .unwrap()
                            .iter()
                            .map(child)
                            .collect::<Result<_>>()?,
                    ),
                    Schemas::Single => nested(value, depth + 1)?,
                    Schemas::None => value.clone(),
                };
                Ok((key.clone(), result))
            })
            .collect::<Result<_>>()
            .map(Value::Object)
    }
}

fn check_resource(id: &str) -> Result<()> {
    if id == COMMON_09 {
        bail!("migrate legacy common types reference {id} to {COMMON_1}");
    }
    Ok(())
}

fn check_version(document: &Value) -> Result<()> {
    if let Some(version) = document.get("protocolVersion")
        && version != "1.0"
    {
        bail!("migrate catalog protocolVersion {version} to 1.0");
    }
    Ok(())
}

fn resolve(document: &Value, path: &Path) -> Result<Value> {
    check_version(document)?;
    let doc = Document::new(path, document)?;
    let catalog = doc.resolve(document, &doc.root_id, &BTreeSet::new(), 0)?;
    check_version(&catalog)?;
    Ok(catalog)
}

fn annotation_keyword(key: &str) -> bool {
    matches!(
        key,
        "title"
            | "description"
            | "default"
            | "examples"
            | "deprecated"
            | "readOnly"
            | "writeOnly"
            | "$comment"
            | "$defs"
            | "$schema"
            | "$id"
    )
}
fn annotations_only(schema: &Value) -> bool {
    schema
        .as_object()
        .is_some_and(|object| object.keys().all(|key| annotation_keyword(key)))
}

fn known_type(schema: &Value) -> Option<&str> {
    if schema.get("if").is_some() || schema.get("then").is_some() {
        return None;
    }
    if let Some(kind) = schema["type"].as_str() {
        return Some(kind);
    }
    if let Some(layers) = schema["allOf"].as_array() {
        return layers.iter().find_map(known_type);
    }
    for keyword in ["anyOf", "oneOf"] {
        if let Some(layers) = schema[keyword].as_array() {
            let first = layers.first().and_then(known_type)?;
            return layers
                .iter()
                .all(|layer| known_type(layer) == Some(first))
                .then_some(first);
        }
    }
    None
}
fn normalize_conjunction(mut schema: Value, inherited_type: Option<&str>) -> Value {
    if schema.get("if").is_some() || schema.get("then").is_some() {
        return schema;
    }
    let kind = known_type(&schema).or(inherited_type).map(str::to_owned);
    if let Some(reference) = schema["$ref"].as_str() {
        let mut target = json!({"$ref": reference});
        let mut siblings = schema.as_object().unwrap().clone();
        siblings.remove("$ref");
        let siblings = Value::Object(siblings);
        if annotations_only(&siblings) {
            // A symbolic reference is already a complete layer. In particular,
            // do not copy an inherited type onto it on repeated normalization.
            return schema;
        }
        // Symbolic common types are not fetched, but their adjacent assertions
        // constrain the same value just like the siblings of a resolved ref.
        intersect_schemas(
            &mut target,
            normalize_conjunction(siblings, kind.as_deref()),
        );
        return target;
    }
    let compact_enum = enum_matches_type(&schema);
    let Some(object) = schema.as_object_mut() else {
        return schema;
    };
    let mut constraints = Vec::new();
    // Keep adjacent applicators and scalar assertions independent: each
    // keyword constrains the same instance, including without a local $ref.
    for keyword in ["allOf", "anyOf", "oneOf", "enum"] {
        if keyword == "enum" && compact_enum {
            continue;
        }
        if let Some(value) = object.remove(keyword) {
            let value = if keyword != "enum" {
                match value.as_array() {
                    Some(layers) => Value::Array(
                        layers
                            .iter()
                            .cloned()
                            .map(|layer| normalize_conjunction(layer, kind.as_deref()))
                            .collect(),
                    ),
                    None => value,
                }
            } else {
                value
            };
            // Retain the applicator even with no unconditional layers. Its
            // existing language-specific approximation belongs to the output type.
            constraints.push(json!({keyword: value}));
        }
    }
    if !annotations_only(&schema) {
        // Partial keywords only receive a type already guaranteed by this
        // conjunction. Required-only objects retain unknown field types.
        if schema.get("type").is_none()
            && let Some(kind) = kind
        {
            schema["type"] = json!(kind);
        }
        constraints.push(schema.clone());
    }
    let mut layers = constraints.into_iter();
    let Some(mut result) = layers.next() else {
        return schema;
    };
    for layer in layers {
        intersect_schemas(&mut result, layer);
    }
    result
}
// An explicit scalar type adds no constraint when every enum value already
// has that type. Keep these common enums compact in all generated languages.
fn enum_matches_type(schema: &Value) -> bool {
    schema["enum"].as_array().is_some_and(|values| {
        !values.is_empty()
            && values.iter().all(|value| match schema["type"].as_str() {
                Some("string") => value.is_string(),
                Some("number") => value.is_number(),
                Some("integer") => value.is_i64() || value.is_u64(),
                Some("boolean") => value.is_boolean(),
                Some("null") => value.is_null(),
                _ => false,
            })
    })
}

// A local $ref and its siblings are conjunctive in JSON Schema 2020-12.
// Use the same normalization as ordinary property and array-item schemas.
fn compose_reference(mut target: Value, mut siblings: Value) -> Value {
    if annotations_only(&siblings) {
        return target;
    }
    if annotations_only(&target) {
        return siblings;
    }
    let kind = known_type(&target)
        .or_else(|| known_type(&siblings))
        .map(str::to_owned);
    target = normalize_conjunction(target, kind.as_deref());
    siblings = normalize_conjunction(siblings, kind.as_deref());
    intersect_schemas(&mut target, siblings);
    target
}
fn validate_enums(schema: &Value) -> Result<()> {
    if let Some(values) = schema.get("enum") {
        let values = values
            .as_array()
            .context("unsupported enum: expected a non-empty array of JSON scalar values")?;
        if values.is_empty() || values.iter().any(|v| v.is_array() || v.is_object()) {
            bail!("unsupported enum: expected a non-empty array of JSON scalar values");
        }
    }
    for key in ["items", "additionalProperties"] {
        if let Some(child) = schema.get(key) {
            validate_enums(child)?;
        }
    }
    if let Some(properties) = schema["properties"].as_object() {
        for child in properties.values() {
            validate_enums(child)?;
        }
    }
    for key in ["allOf", "anyOf", "oneOf"] {
        if let Some(children) = schema[key].as_array() {
            for child in children {
                validate_enums(child)?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
fn ty(schema: &Value, lang: Language) -> Result<String> {
    Ok(Type::analyze(schema, &Constraints::new(&[schema]))?.render(lang))
}

fn common_type(name: &str) -> Option<[&'static str; 3]> {
    Some(match name {
        "ComponentId" | "Child" => ["string", "str", "String"],
        "ChildList" => [
            "string[] | { componentId: string; path: string }",
            "list[str] | dict[str, str]",
            "Value",
        ],
        "DataBinding" => ["DataBinding", "DataBinding", "Value"],
        "FunctionCall" => ["FunctionCall", "FunctionCall", "Value"],
        "DynamicValue" => ["DynamicValue", "Any", "Value"],
        "DynamicString" => ["DynamicString", "DynamicString", "Value"],
        "DynamicNumber" => ["DynamicNumber", "DynamicNumber", "Value"],
        "DynamicBoolean" => ["DynamicBoolean", "DynamicBoolean", "Value"],
        "DynamicStringList" => ["DynamicStringList", "DynamicStringList", "Value"],
        "AccessibilityAttributes" => ["ExpressionFields<Accessibility>", "Accessibility", "Value"],
        "CheckRule" => ["ExpressionFields<CheckRule>", "CheckRule", "Value"],
        "Action" => ["ExpressionFields<WireAction>", "dict[str, Any]", "Value"],
        _ => return None,
    })
}
impl Type {
    fn render(&self, lang: Language) -> String {
        use Language::*;
        let union = |items: &[Type]| {
            items
                .iter()
                .map(|item| item.render(lang))
                .collect::<Vec<_>>()
                .join(" | ")
        };
        match self {
            Self::Named(names) => names[lang as usize].to_owned(),
            Self::Intersection(layers) => {
                let values: Vec<_> = layers.iter().map(|item| item.render(lang)).collect();
                match values.as_slice() {
                    [only] => only.clone(),
                    [first, ..] if lang == Py && values.iter().all(|v| v == first) => first.clone(),
                    _ if lang == Py => "Any".into(),
                    _ if lang == Rs => "Value".into(),
                    [] => "unknown".into(),
                    // Intersections bind more tightly than unions.
                    _ => values
                        .iter()
                        .map(|v| {
                            if v.contains('|') {
                                format!("({v})")
                            } else {
                                v.clone()
                            }
                        })
                        .collect::<Vec<_>>()
                        .join(" & "),
                }
            }
            Self::ExpressionChoice {
                expressions,
                literals,
            } => {
                if lang == Rs {
                    return "Value".into();
                }
                let e = union(expressions);
                let l = union(literals);
                match (lang, l.is_empty()) {
                    (Ts, true) => format!("ExpressionChoice<{e}>"),
                    (Ts, false) => format!("ExpressionChoice<{e}, {l}>"),
                    (_, true) => e,
                    _ => format!("{e} | {l}"),
                }
            }
            Self::Union(branches) if lang != Rs => union(branches),
            Self::Union(_) => "Value".into(),
            Self::Array(item) => {
                let item = item.render(lang);
                match lang {
                    Ts if item.contains(['|', '&']) => format!("({item})[]"),
                    Ts => format!("{item}[]"),
                    Py => format!("list[{item}]"),
                    Rs => format!("Vec<{item}>"),
                }
            }
            Self::Object(fields, extra) => match lang {
                Ts if fields.is_empty() => format!(
                    "Record<string, {}>",
                    extra
                        .as_ref()
                        .map_or_else(|| "unknown".to_owned(), |kind| kind.render(lang))
                ),
                Ts => {
                    let fallback = extra.as_ref().map(|kind| kind.render(lang));
                    let mut types: Vec<_> = fallback.iter().cloned().collect();
                    let mut members = Vec::new();
                    for field in fields {
                        let value = field
                            .kind
                            .as_ref()
                            .map(|kind| kind.render(lang))
                            .or_else(|| fallback.clone())
                            .unwrap_or_else(|| "unknown".into());
                        members.push(format!(
                            "{}{}: {value}",
                            quote(&field.name),
                            if field.required { "" } else { "?" }
                        ));
                        // A TypeScript index signature includes the named keys too.
                        if fallback.is_some() && !types.contains(&value) {
                            types.push(value);
                        }
                    }
                    if fallback.is_some() {
                        if fields.iter().any(|f| !f.required) {
                            types.push("undefined".into());
                        }
                        members.push(format!("[key: string]: {}", types.join(" | ")));
                    }
                    format!("{{ {} }}", members.join("; "))
                }
                Py => "dict[str, Any]".into(),
                Rs => "Value".into(),
            },
            Self::Enum(values) => match lang {
                Ts => values
                    .iter()
                    .map(Value::to_string)
                    .collect::<Vec<_>>()
                    .join(" | "),
                Py => {
                    // Python Literal supports integers, but not floating-point values.
                    let literals = values
                        .iter()
                        .filter(|v| !v.is_f64())
                        .map(|v| match v {
                            Value::Bool(true) => "True".into(),
                            Value::Bool(false) => "False".into(),
                            Value::Null => "None".into(),
                            _ => v.to_string(),
                        })
                        .collect::<Vec<_>>();
                    let mut kinds = Vec::new();
                    if !literals.is_empty() {
                        kinds.push(format!("Literal[{}]", literals.join(", ")));
                    }
                    if values.iter().any(Value::is_f64) {
                        kinds.push("float".into());
                    }
                    kinds.join(" | ")
                }
                // Nested enums and non-string property enums use types that preserve
                // JSON values; serde's renamed unit variants only serialize strings.
                Rs if values.iter().all(Value::is_string) => "String".into(),
                Rs if values.iter().all(Value::is_boolean) => "bool".into(),
                Rs if values.iter().all(Value::is_number) => "serde_json::Number".into(),
                Rs if values.iter().all(Value::is_null) => "()".into(),
                Rs => "Value".into(),
            },
        }
    }
}
fn add_component_property(properties: &mut Map<String, Value>, name: &str, schema: Value) {
    let Some(previous) = properties.get_mut(name) else {
        properties.insert(name.into(), schema);
        return;
    };
    intersect_schemas(previous, schema);
}
fn intersect_schemas(previous: &mut Value, schema: Value) {
    if *previous == schema {
        return;
    }
    // Repeated properties constrain the same value. Keep every schema rather
    // than letting the traversal order select one layer's constraints.
    if previous.as_object().is_some_and(|object| object.len() == 1)
        && let Some(layers) = previous.get_mut("allOf").and_then(Value::as_array_mut)
    {
        if !layers.contains(&schema) {
            layers.push(schema);
        }
    } else {
        *previous = json!({"allOf": [std::mem::take(previous), schema]});
    }
}
fn collect_component_properties(
    schema: &Value,
    properties: &mut Map<String, Value>,
    required: &mut BTreeSet<String>,
) -> Result<()> {
    collect_properties(schema, schema, properties, required)
}

fn collect_properties(
    root: &Value,
    schema: &Value,
    properties: &mut Map<String, Value>,
    required: &mut BTreeSet<String>,
) -> Result<()> {
    for keyword in ["anyOf", "oneOf"] {
        if schema.get(keyword).is_some() {
            bail!(
                "unsupported component-level {keyword}; unions are supported only in property schemas"
            );
        }
    }
    if let Some(reference) = schema["$ref"].as_str() {
        if common_name(reference) == Some("ComponentCommon") {
            add_component_property(
                properties,
                if declares_property(root, "accessibility")
                    || declares_property(root, "@accessibility")
                {
                    "@accessibility"
                } else {
                    "accessibility"
                },
                json!({"$ref":"https://a2ui.org/specification/v1_0/common_types.json#/$defs/AccessibilityAttributes"}),
            );
        } else if common_name(reference) == Some("Checkable") {
            add_component_property(
                properties,
                "@checks",
                json!({"type":"array","items":{"$ref":"https://a2ui.org/specification/v1_0/common_types.json#/$defs/CheckRule"}}),
            );
        } else {
            bail!("unsupported component mixin: {reference}");
        }
    }
    if let Some(props) = schema["properties"].as_object() {
        for (key, value) in props {
            if key != "component" && key != "id" {
                add_component_property(properties, key, value.clone());
            }
        }
    }
    if let Some(keys) = schema["required"].as_array() {
        required.extend(keys.iter().filter_map(Value::as_str).map(str::to_owned));
    }
    if let Some(layers) = schema["allOf"].as_array() {
        for (index, layer) in layers.iter().enumerate() {
            collect_properties(root, layer, properties, required)
                .with_context(|| format!("allOf[{index}]"))?;
        }
    }
    Ok(())
}
fn model(catalog: Value, name: Option<&str>, hash: String) -> Result<Model> {
    let name = identifier(
        name.or_else(|| catalog["title"].as_str())
            .unwrap_or("GeneratedCatalog"),
    );
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        bail!("invalid catalog name");
    }
    let mut components = Vec::new();
    for (component, schema) in catalog["components"]
        .as_object()
        .context("catalog must contain a components object")?
    {
        let mut properties = Map::new();
        let mut required = BTreeSet::new();
        collect_component_properties(schema, &mut properties, &mut required)
            .with_context(|| format!("component {component:?}"))?;
        // Required keys need not have a property schema. Fill them only after
        // every allOf layer has had a chance to supply their value constraints.
        for key in &required {
            if key != "component" && key != "id" {
                properties.entry(key.clone()).or_insert_with(|| json!({}));
            }
        }
        // A name introduced by another layer (even just via required)
        // still receives this layer's dictionary constraints.
        let mut layers = Vec::new();
        conjuncts(schema, &mut layers);
        let inline_id = layers
            .iter()
            .any(|layer| layer["properties"].get("id").is_some());
        for layer in layers {
            validate_wire_positions(layer, component)?;
            if let Some(extra) = layer.get("additionalProperties").filter(|v| v.is_object()) {
                for (key, property) in properties.iter_mut() {
                    if layer["properties"].get(key).is_none() {
                        if layer["patternProperties"]
                            .as_object()
                            .is_some_and(|p| !p.is_empty())
                        {
                            continue;
                        }
                        intersect_schemas(property, extra.clone());
                    }
                }
            }
        }
        let custom = |key: &str| match key {
            "metadata" | "catalogId" => catalog["protocolVersion"] == "1.0" || !inline_id,
            "accessibility" | "checks" => declares_property(schema, key),
            _ => false,
        };
        components.push(Component {
            name: component.clone(),
            properties: properties
                .into_iter()
                .map(|(name, schema)| {
                    let literal = custom(&name);
                    let needed = required.contains(&name);
                    Property::analyze(name.clone(), schema, needed, literal).map_err(|error| {
                        anyhow::anyhow!("component {component:?}, property {name:?}: {error:#}")
                    })
                })
                .collect::<Result<_>>()?,
        });
    }
    let id = catalog
        .get("catalogId")
        .or_else(|| catalog.get("$id"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .into();
    Ok(Model {
        id,
        name,
        hash,
        components,
    })
}
fn rust_enum_name(component: &Component, property: &Property) -> String {
    let mut suffix = identifier(&upper_first(&property.name));
    suffix.retain(|c| c.is_ascii_alphanumeric() || c == '_');
    if suffix.is_empty() || suffix == "_" {
        suffix = "Value".into();
    }
    // Normalize before reserving preferred names so punctuation and numeric
    // prefixes cannot bypass collision allocation or produce invalid types.
    let name = format!("{}{}", identifier(&component.name), upper_first(&suffix));
    if name == "Self" {
        "SelfValue".into()
    } else {
        name
    }
}
fn typescript_type_symbols(kind: &str) -> BTreeSet<String> {
    let mut symbols = BTreeSet::new();
    let mut chars = kind.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '"' {
            // Generated string literals and property names use JSON quoting.
            // Ignore their contents, including escaped quotes and backslashes.
            while let Some(c) = chars.next() {
                if c == '\\' {
                    chars.next();
                } else if c == '"' {
                    break;
                }
            }
        } else if c.is_ascii_alphabetic() || c == '_' || c == '$' {
            let mut symbol = String::from(c);
            while let Some(c) =
                chars.next_if(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '$')
            {
                symbol.push(c);
            }
            symbols.insert(symbol);
        }
    }
    symbols
}

// A name supplied only by ComponentCommon or Checkable is an envelope
// attribute. Preserve names declared by the component itself as data.
fn declares_property(schema: &Value, key: &str) -> bool {
    schema["properties"].get(key).is_some()
        || schema["required"]
            .as_array()
            .is_some_and(|names| names.iter().any(|name| name == key))
        || schema["allOf"]
            .as_array()
            .is_some_and(|layers| layers.iter().any(|s| declares_property(s, key)))
}

// '*' denotes an array element. Keep dotted and wildcard property names literal.
fn site_segment(key: &str) -> String {
    key.replace('~', "~0").replace('.', "~1").replace('*', "~2")
}

type Sites = BTreeMap<String, &'static str>;

// Strict expression sites share the same wire conversion. Their role only
// controls which SDK inputs may reach that conversion.
fn is_expression_site(role: &str) -> bool {
    matches!(
        role,
        "expression"
            | "binding"
            | "nullable-binding"
            | "binding-value"
            | "call"
            | "nullable-call"
            | "call-value"
            | "expression-object"
            | "nullable-expression-object"
            | "expression-value"
    )
}

fn union_site(left: &'static str, right: &'static str) -> &'static str {
    if left == right {
        return left;
    }
    if left == "expression" || right == "expression" {
        return "expression";
    }
    let literal = left.ends_with("-value") || right.ends_with("-value");
    let nullable = left.starts_with("nullable-") || right.starts_with("nullable-");
    let shape = |role: &str| {
        if role.contains("binding") {
            1
        } else if role.contains("call") {
            2
        } else {
            3
        }
    };
    expression_site(shape(left) | shape(right), literal, nullable)
}

fn expression_site(shape: u8, literal: bool, nullable: bool) -> &'static str {
    match (shape, literal, nullable) {
        (1, true, _) => "binding-value",
        (1, false, true) => "nullable-binding",
        (1, false, false) => "binding",
        (2, true, _) => "call-value",
        (2, false, true) => "nullable-call",
        (2, false, false) => "call",
        (_, true, _) => "expression-value",
        (_, false, true) => "nullable-expression-object",
        (_, false, false) => "expression-object",
    }
}

fn add_site(out: &mut Sites, path: String, role: &'static str) -> Result<()> {
    let previous = out.entry(path.clone()).or_insert(role);
    if *previous == "literal" || (*previous == "expression" && is_expression_site(role)) {
        *previous = role;
    } else if role != "literal"
        && !(role == "expression" && is_expression_site(previous))
        && *previous != role
    {
        bail!("{path}: conflicting wire roles {previous} and {role}");
    }
    Ok(())
}

fn conjuncts<'a>(schema: &'a Value, layers: &mut Vec<&'a Value>) {
    layers.push(schema);
    if let Some(parts) = schema["allOf"].as_array() {
        for part in parts {
            conjuncts(part, layers);
        }
    }
}

// A literal marker only changes conversion when it prevents a typed
// dictionary fallback from matching this field or one of its descendants.
fn conversion_sites_for(layers: &[&Value], path: &str, conjunctive: bool) -> Result<Sites> {
    let mut sites = Sites::new();
    layer_sites(layers, path, &mut sites, analysis::ALL, None, conjunctive)?;
    let mut typed_defaults = BTreeSet::new();
    for (site, role) in &sites {
        if *role != "literal" {
            for (index, _) in site.match_indices(".~3") {
                typed_defaults.insert(site[..index].to_owned());
            }
        }
    }
    sites.retain(|site, role| {
        *role != "literal"
            || site
                .rsplit_once('.')
                .is_some_and(|(parent, key)| key != "~3" && typed_defaults.contains(parent))
    });
    Ok(sites)
}

// Expression conversion recursively visits the values of plain objects.
// A required field distinct from a binding or call discriminates this form
// (e.g. Basic Icon.name.svgPath). Never promote arbitrary literal fields.
fn expression_fields(schema: &Value, sites: &Sites, path: &str) -> bool {
    let Some(properties) = schema["properties"].as_object() else {
        return false;
    };
    schema["type"] == "object"
        && schema["additionalProperties"] == false
        && schema.get("patternProperties").is_none()
        && schema["required"].as_array().is_some_and(|keys| {
            keys.iter().any(|key| {
                key.as_str().is_some_and(|key| {
                    properties.contains_key(key)
                        && !matches!(key, "path" | "call" | "args" | "returnType" | "catalogId")
                })
            })
        })
        && properties.len() == sites.len()
        && properties.keys().all(|key| {
            !key.starts_with('@')
                && sites
                    .get(&format!("{path}.{}", site_segment(key)))
                    .is_some_and(|role| is_expression_site(role))
        })
}

fn select_conversions<'a>(
    alternatives: &[analysis::Branch<'a>],
    keyword: &str,
    path: &str,
    layers: &[&'a Value],
    kind: analysis::Kinds,
    inherited_call: bool,
) -> Result<Option<Vec<&'a Value>>> {
    let alternatives_in_kind = alternatives
        .iter()
        .filter(|(_, scope)| scope.kinds() & kind != 0);
    let call = inherited_call
        || layers.iter().any(|layer| {
            matches!(
                analysis::WireType::of(layer),
                Some(analysis::WireType::Call)
            )
        });
    let names = Constraints::named_call_branches(alternatives, kind, call);
    // A shared FunctionCall fixes the root wire shape. A disjoint set of
    // named branches contributes only the validators selected by that name.
    // Their argument layers must not be joined for conversion comparison.
    if call
        && names
            .as_ref()
            .is_some_and(|groups| groups.iter().all(|names| !names.is_empty()))
    {
        return Ok(None);
    }
    let named_calls = names.is_some()
        || alternatives_in_kind
            .clone()
            .any(|(_, scope)| scope.has_named_calls(kind));
    let alternatives = alternatives_in_kind;
    let expression = alternatives
        .clone()
        .any(|(_, scope)| scope.expression_shape(kind & analysis::OBJECT));
    let binding = alternatives
        .clone()
        .any(|(_, scope)| scope.admits_binding(kind));
    let split_arguments = named_calls
        || (alternatives
            .clone()
            .any(|(_, scope)| scope.expression_shape(kind))
            && alternatives.clone().all(|(_, scope)| {
                scope.kinds() & analysis::OBJECT == 0 || scope.expression_shape(kind)
            }))
        || binding
            && alternatives.clone().any(|(branch, _)| {
                branch["additionalProperties"] == false
                    && branch["properties"].get("args").is_some()
            });
    let mut literal_string = false;
    let mut candidates = Vec::new();
    for (branch, scope) in alternatives {
        // A child of this candidate sees the chosen branch, not competing
        // definitions of the same property from sibling branches.
        let shared: Vec<_> = layers
            .iter()
            .copied()
            .filter(|layer| {
                !split_arguments
                    || !layer[keyword].as_array().is_some_and(|group| {
                        group.iter().any(|member| std::ptr::eq(member, *branch))
                    })
            })
            .collect();
        let own = scope.conversions(path, shared.clone(), kind)?;
        let mut sites = conversion_sites_for(&own, path, named_calls)?;
        let candidate: Vec<_> = layers
            .iter()
            .copied()
            .chain(own[shared.len()..].iter().copied())
            .collect();
        let shapes = scope.kinds() & kind;
        if sites.is_empty() && shapes & (analysis::OBJECT | analysis::ARRAY) == 0 {
            literal_string |= shapes & analysis::STRING != 0;
            continue;
        }
        // The expression encoder traverses arrays. An array of unchanged
        // literals is compatible, whereas child IDs or expression sites
        // need their own conversion to remain reachable.
        if expression && sites.is_empty() && scope.preserves_expression_literals(kind) {
            continue;
        }
        if binding && expression_fields(branch, &sites, path) {
            continue;
        }
        if named_calls || sites.get(path).is_some_and(|role| is_expression_site(role)) {
            // Expression encoding already visits call arguments. Only the
            // selected branch needs to keep their additional validators.
            let args = format!("{path}.args");
            let argument = format!("{args}.");
            sites.retain(|site, role| {
                !(site == &args && *role == "fields"
                    || site.starts_with(&argument) && (named_calls || is_expression_site(role)))
            });
        }
        // Scalar siblings do not change which container a nested site consumes.
        let container_kinds = shapes & (analysis::ARRAY | analysis::OBJECT);
        let shapes = if container_kinds != 0 && !sites.contains_key(path) {
            container_kinds
        } else {
            shapes
        };
        candidates.push((shapes, candidate, sites));
    }

    // Ignore conversion-free scalars before dispatching by shape. Array
    // items and object fields occupy disjoint paths in all three SDKs.
    let split_by_container = candidates
        .iter()
        .all(|(kind, _, _)| matches!(*kind, analysis::ARRAY | analysis::OBJECT))
        && candidates
            .iter()
            .any(|(kind, _, _)| *kind == analysis::ARRAY)
        && candidates
            .iter()
            .any(|(kind, _, _)| *kind == analysis::OBJECT);
    let inherited = conversion_sites_for(layers, path, named_calls)?;
    let mut selected = BTreeMap::new();
    let mut combined = layers.to_vec();
    for (kind, candidate, sites) in candidates {
        let array = split_by_container && kind == analysis::ARRAY;
        if let Some(common) = selected.get(&array) {
            let common: &Sites = common;
            if common.len() != sites.len()
                || common.iter().any(|(key, role)| {
                    sites.get(key).is_none_or(|next| {
                        next != role && !(is_expression_site(next) && is_expression_site(role))
                    })
                })
            {
                bail!("{path}: ambiguous {keyword} wire roles");
            }
            continue;
        }
        if literal_string && sites.get(path) == Some(&"child") {
            bail!("{path}: ambiguous {keyword} wire roles");
        }
        let added = &candidate[layers.len()..];
        if split_by_container {
            // A root conversion would consume both shapes before the SDK
            // visits their fields.
            for (site, role) in &sites {
                if inherited.get(site) == Some(role) {
                    continue;
                }
                let suffix = &site[path.len()..];
                if suffix.is_empty() || suffix.starts_with(".*") != array {
                    bail!("{path}: ambiguous {keyword} wire roles");
                }
            }
        }
        selected.insert(array, sites);
        combined.extend_from_slice(added);
    }
    Ok((combined.len() > layers.len()).then_some(combined))
}

fn wire_sites(schema: &Value, path: &str, out: &mut Sites) -> Result<()> {
    path_sites(&[schema], path, out)
}

fn path_sites(schemas: &[&Value], path: &str, out: &mut Sites) -> Result<()> {
    Constraints::new(schemas).sites(path, out)
}

// Generated paths support all array elements and unmatched dictionary keys,
// but cannot distinguish tuple offsets or regex matches from their fallbacks.
fn validate_wire_positions(schema: &Value, path: &str) -> Result<()> {
    let reject_typed = |keyword: &str, child: &Value| -> Result<()> {
        let mut sites = Sites::new();
        wire_sites(child, path, &mut sites).with_context(|| format!("{path}: {keyword}"))?;
        if sites.values().any(|role| *role != "literal") {
            bail!(
                "{path}: {keyword} cannot represent typed wire conversions in generated bindings"
            );
        }
        Ok(())
    };
    if let Some(patterns) = schema["patternProperties"]
        .as_object()
        .filter(|p| !p.is_empty())
    {
        for sub in patterns.values().chain(schema.get("additionalProperties")) {
            reject_typed("patternProperties", sub)?;
        }
    }
    if let Some(prefix) = schema["prefixItems"].as_array().filter(|p| !p.is_empty()) {
        for sub in prefix.iter().chain(schema.get("items")) {
            reject_typed("prefixItems", sub)?;
        }
    }
    Ok(())
}

fn layer_sites(
    layers: &[&Value],
    path: &str,
    out: &mut Sites,
    kinds: analysis::Kinds,
    inherited: Option<analysis::WireType>,
    conjunctive: bool,
) -> Result<()> {
    let mut properties = BTreeSet::new();
    let mut items = Vec::new();
    let mut extras = Vec::new();
    for schema in layers {
        validate_wire_positions(schema, path)?;
        if let Some(wire) = analysis::WireType::of(schema) {
            wire.sites(path, out)?;
        }
        if let Some(extra) = schema.get("additionalProperties").filter(|v| v.is_object()) {
            extras.push(extra);
        }
        if let Some(props) = schema["properties"].as_object() {
            properties.extend(props.keys());
        }
        if let Some(item) = schema.get("items") {
            items.push(item);
        }
    }
    let mut scope = Constraints::new(layers);
    scope.inherited = inherited;
    if conjunctive {
        scope.conjunctive_layers();
    }
    if kinds & analysis::ARRAY != 0 && !items.is_empty() {
        scope
            .child(analysis::Position::Item)
            .sites(&format!("{path}.*"), out)?;
    }
    // ~3 matches dictionary entries without an exact site. Each allOf layer
    // excludes only its own declared properties from its fallback.
    if !extras.is_empty() {
        let wildcard = format!("{path}.~3");
        add_site(out, wildcard.clone(), "literal")?;
        scope
            .child(analysis::Position::Extra(&Value::Null))
            .sites(&wildcard, out)?;
    }
    for key in properties {
        let name = if key.starts_with('@') {
            scope.sdk_property(key)?
        } else {
            key.to_owned()
        };
        let field = format!("{path}.{}", site_segment(&name));
        if !extras.is_empty() {
            add_site(out, field.clone(), "literal")?;
        }
        scope
            .child(analysis::Position::Property(key))
            .sites(&field, out)?;
    }
    Ok(())
}

fn render(m: &Model, lang: Language) -> Result<String> {
    let mut sites = vec![];
    use Language::*;
    for component in &m.components {
        validate_component_name(&component.name, lang)?;
        if matches!(lang, Ts | Py) && component.properties.iter().any(|p| p.name == "key") {
            let language = if lang == Ts { "TypeScript" } else { "Python" };
            bail!(
                "component {:?}, property \"key\": reserved for the {language} builder's node key; rename this property to generate {language} bindings",
                component.name
            );
        }
    }
    let comment = if lang == Py { "#" } else { "//" };
    // Catalog IDs are untrusted; keep every source-language line terminator
    // inside the comment without changing the runtime catalog ID.
    let comment_id =
        m.id.replace('\r', "\\r")
            .replace('\n', "\\n")
            .replace('\u{2028}', "\\u2028")
            .replace('\u{2029}', "\\u2029");
    // Python recognizes encoding declarations even inside this first-line
    // comment; a codec such as unicode_escape could undo the escaping above.
    let comment_id = if lang == Py {
        comment_id
            .replace("coding:", "coding\\x3a")
            .replace("coding=", "coding\\x3d")
    } else {
        comment_id
    };
    let header = format!(
        "{comment} Generated by omochi-ui from catalog {}\n{comment} Source SHA-256: {}\n",
        comment_id, m.hash
    );
    let mut bodies = Vec::new();
    let mut enums = Vec::new();
    let mut typescript_symbols = BTreeSet::new();
    let mut rust_types: BTreeSet<String> = [
        "ComponentProps",
        "JsonObject",
        "Serialize",
        "Value",
        "Option",
        "String",
        "Vec",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    let mut preferred_enum_names = BTreeSet::new();
    if lang == Rs {
        for c in &m.components {
            rust_types.insert(format!("{}Props", c.name));
            for p in &c.properties {
                if p.string_enum.is_some() {
                    preferred_enum_names.insert(rust_enum_name(c, p));
                }
            }
        }
    }
    for c in &m.components {
        let functional_typed_dict =
            lang == Py && c.properties.iter().any(|p| !python_class_field(&p.name));
        let mut props = Vec::new();
        let mut rust_fields = BTreeSet::new();
        for p in &c.properties {
            let mut kind = p.kind.render(lang);
            if lang == Ts {
                typescript_symbols.extend(typescript_type_symbols(&kind));
            }
            if lang == Rs
                && let Some(values) = &p.string_enum
            {
                let base = rust_enum_name(c, p);
                kind = base.clone();
                let mut suffix = 2;
                if !rust_types.insert(kind.clone()) {
                    loop {
                        kind = format!("{base}{suffix}");
                        suffix += 1;
                        // A suffix must not steal another property's ordinary name.
                        if !preferred_enum_names.contains(&kind) && rust_types.insert(kind.clone())
                        {
                            break;
                        }
                    }
                }
                let mut used = BTreeSet::new();
                let variants = values
                    .iter()
                    .map(|v| {
                        let raw = v.as_str().unwrap();
                        let mut base = identifier(&upper_first(raw));
                        base.retain(|c| c.is_ascii_alphanumeric() || c == '_');
                        if base.is_empty() || base == "_" {
                            base = "Value".into();
                        } else if base == "Self" {
                            base = "SelfValue".into();
                        }
                        let mut variant = base.clone();
                        let mut suffix = 2;
                        while !used.insert(variant.clone()) {
                            variant = format!("{base}{suffix}");
                            suffix += 1;
                        }
                        format!("    #[serde(rename = {raw:?})]\n    {variant},")
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                enums.push(format!(
                    "#[derive(Clone, Debug, Serialize)]\npub enum {kind} {{\n{variants}\n}}"
                ));
            }
            props.push(match lang {
                Ts => format!(
                    "  {}{}: {kind}",
                    quote(&p.name),
                    if p.required { "" } else { "?" }
                ),
                Py => format!(
                    "    {}: {}{}",
                    if functional_typed_dict {
                        quote(&p.name)
                    } else {
                        p.name.clone()
                    },
                    if p.required {
                        format!("Required[{kind}]")
                    } else {
                        kind
                    },
                    if functional_typed_dict { "," } else { "" }
                ),
                Rs => {
                    let field =
                        rust_field(&p.name).with_context(|| format!("component {}", c.name))?;
                    if !rust_fields.insert(field.clone()) {
                        bail!(
                            "component {}: property {:?} collides with another Rust field {field}",
                            c.name,
                            p.name
                        );
                    }
                    format!(
                        "    #[serde(rename = {:?})]\n{}    pub {}: {},",
                        p.name,
                        if p.required {
                            ""
                        } else {
                            "    #[serde(skip_serializing_if = \"Option::is_none\")]\n"
                        },
                        field,
                        if p.required {
                            kind
                        } else {
                            format!("Option<{kind}>")
                        }
                    )
                }
            });
        }
        let props = props.join("\n");
        let mut rust_fields = vec![];
        for p in &c.properties {
            for (field, kind) in &p.sites {
                let entry = format!("{}, {}, {}", quote(&c.name), quote(field), quote(kind));
                match lang {
                    Ts => sites.push(format!("[{entry}]")),
                    Py => sites.push(format!("({entry})")),
                    Rs => rust_fields.push(format!("({field:?}, {kind:?})")),
                }
            }
        }
        let rust_sites = if rust_fields.is_empty() {
            String::new()
        } else {
            format!(
                "\n    const WIRE_SITES: &'static [(&'static str, &'static str)] = &[{}];",
                rust_fields.join(", ")
            )
        };
        bodies.push(match lang {
            Ts => format!("export interface {}Props {{\n{props}\n}}", c.name),
            Py if functional_typed_dict => format!("{}Props = TypedDict({}, {{\n{props}\n}}, total=False)", c.name, quote(&format!("{}Props", c.name))),
            Py => format!("class {}Props(TypedDict, total=False):\n{}", c.name, if props.is_empty() { "    pass" } else { &props }),
            Rs => format!("#[derive(Clone, Debug, Serialize)]\npub struct {}Props {{\n{props}\n}}\nimpl ComponentProps for {}Props {{\n    const NAME: &'static str = {};{rust_sites}\n    fn into_props(self) -> JsonObject {{ serde_json::to_value(self).unwrap().as_object().unwrap().clone() }}\n}}", c.name, c.name, quote(&c.name)),
        });
    }
    let body = bodies.join("\n\n");
    let sites = if sites.is_empty() {
        String::new()
    } else if lang == Ts {
        format!(", wireSites: [{}]", sites.join(", "))
    } else {
        format!(", wire_sites=({},)", sites.join(", "))
    };
    let name = &m.name;
    let constant = name.to_uppercase();
    let id = quote(&m.id);
    Ok(match lang {
        Ts => {
            let mut imports = vec!["CatalogDefinition"];
            imports.extend(
                [
                    "Accessibility",
                    "CheckRule",
                    "DataBinding",
                    "DynamicBoolean",
                    "DynamicNumber",
                    "DynamicString",
                    "DynamicStringList",
                    "DynamicValue",
                    "FunctionCall",
                    "V1CheckRule",
                    "WireAction",
                ]
                .into_iter()
                .filter(|s| typescript_symbols.contains(*s)),
            );
            let map = m
                .components
                .iter()
                .map(|c| format!("  {}: {}Props", quote(&c.name), c.name))
                .collect::<Vec<_>>()
                .join("\n");
            let fields = if typescript_symbols.contains("ExpressionFields") {
                // The SDK's common records also contain expression sites. Context
                // entries, unlike userMessage, can contain arbitrary literal data.
                r#"type ExpressionFields<T> = { [K in keyof T]:
  K extends 'event' ? ExpressionFields<T[K]> : K extends 'context' ? T[K] : ExpressionChoice<T[K]> }

"#
            } else {
                ""
            };
            let choice = if !fields.is_empty() || typescript_symbols.contains("ExpressionChoice") {
                // Match the SDK encoder even for partial or intersected schema
                // constraints. Do not close the ordinary data alternatives.
                r#"type ChoiceKeys<T> = T extends readonly unknown[] ? never : T extends object ? string extends keyof T ? never : keyof T : never
type ExcludeFields<T, Keys extends PropertyKey> = T extends readonly unknown[] ? T :
  T extends object ? T & { [K in Exclude<Keys, keyof T>]?: never } : T
// Strip open JSON index signatures. Preserve the schema's declared fields,
// including type-only bindings, but no additional wire keys.
type ExpressionShape<T> = { [K in keyof T as string extends K ? never : number extends K ? never : K]:
  K extends 'path' | 'call' | 'args' | 'returnType' | 'catalogId' ? T[K] : Extract<T[K], (value: never) => unknown> }
type ExpressionChoice<E, L = never> =
  (E extends readonly unknown[] ? E : E extends object ?
    ExcludeFields<ExpressionShape<E>, ChoiceKeys<L>> &
      ((E extends { path: unknown } ? never : { call: string; args: import('@omochi-ui/sdk').JsonObject; catalogId?: string; path?: never }) |
       (E extends { call: unknown } | { args: unknown } | { returnType: unknown } | { catalogId: unknown } ? never :
        { path: string; call?: never; args?: never; returnType?: never; catalogId?: never })) : E) |
  ExcludeFields<L, Extract<ChoiceKeys<E>, 'path' | 'call'>>

"#
            } else {
                ""
            };
            format!(
                "{header}import type {{ {} }} from '@omochi-ui/sdk'\n\n{choice}{fields}{body}\n\nexport interface {name}ComponentMap {{\n{map}\n}}\n\nexport const {constant}: CatalogDefinition<{name}ComponentMap> = {{ id: {id}, name: {}{sites} }}\n",
                imports.join(", "),
                quote(name)
            )
        }
        Py => {
            let check_rule = if body
                .split(|ch: char| !(ch.is_alphanumeric() || ch == '_'))
                .any(|word| word == "V1CheckRule")
            {
                ", V1CheckRule"
            } else {
                ""
            };
            // Catalog builders deliberately replace the built-in component set.
            // Keep that narrowing explicit without weakening call-site checks.
            let override_comment = "    # This catalog replaces UI.component's built-in signatures.\n    # Only the intentional override mismatch is suppressed; calls stay typed.\n";
            let component = match m.components.as_slice() {
                [] => "    def component(self, /, component: Never, *, key: str, **props: Any) -> None:  # type: ignore[override]  # pyright: ignore[reportIncompatibleMethodOverride]\n        self._append(component, props, key)".to_owned(),
                [c] => format!("    def component(self, /, component: Literal[{}], *, key: str, **props: Unpack[{}Props]) -> None:  # type: ignore[override]  # pyright: ignore[reportIncompatibleMethodOverride]\n        self._append(component, dict(props), key)", quote(&c.name), c.name),
                components => {
                    let overloads = components.iter().enumerate().map(|(i, c)| format!("    @overload{}\n    def component(self, /, component: Literal[{}], *, key: str, **props: Unpack[{}Props]) -> None: ...", if i == 0 { "  # type: ignore[override]" } else { "" }, quote(&c.name), c.name)).collect::<Vec<_>>().join("\n");
                    format!("{overloads}\n    def component(self, /, component: str, *, key: str, **props: Any) -> None:  # pyright: ignore[reportIncompatibleMethodOverride]\n        self._append(component, props, key)")
                }
            };
            // Mixed case and a Base suffix keep the SDK alias distinct from
            // uppercase catalog constants and generated Props/UI classes.
            format!(
                "{header}from typing import Any, Literal, Never, Required, TypedDict, Unpack, overload\nfrom omochi_ui import Catalog, UI as _UIBase\nfrom omochi_ui.catalog import Accessibility, CheckRule, DataBinding, DynamicBoolean, DynamicNumber, DynamicString, DynamicStringList, FunctionCall{check_rule}\n\n{body}\n\nclass {name}UI(_UIBase):\n{override_comment}{component}\n\n{constant} = Catalog(id={id}, name={}, ui_type={name}UI{sites})\n",
                quote(name)
            )
        }
        Rs => {
            let id = format!("{:?}", m.id);
            let enums = enums.join("\n\n");
            let separator = if enums.is_empty() { "" } else { "\n\n" };
            format!(
                "{header}use omochi_ui::{{ComponentProps, JsonObject}};\nuse serde::Serialize;\nuse serde_json::Value;\n\npub const CATALOG_ID: &str = {id};\n\n{enums}{separator}{body}\n"
            )
        }
    })
}
pub fn generate(options: Options) -> Result<()> {
    if options.typescript.is_none() && options.python.is_none() && options.rust.is_none() {
        bail!("at least one output flag is required");
    }
    let file = options.catalog.canonicalize()?;
    let raw = std::fs::read(&file)?;
    let parsed: Value = serde_json::from_slice(&raw)?;
    let resolved = resolve(&parsed, &file)?;
    let model = model(
        resolved,
        options.name.as_deref(),
        hex::encode(Sha256::digest(&raw)),
    )?;
    // Render and check every output before modifying any file.
    let mut outputs = Vec::new();
    for (path, lang) in [
        (options.typescript, Language::Ts),
        (options.python, Language::Py),
        (options.rust, Language::Rs),
    ] {
        if let Some(path) = path {
            outputs.push((path, render(&model, lang)?));
        }
    }
    for (path, content) in &outputs {
        if options.check && std::fs::read_to_string(path).ok().as_ref() != Some(content) {
            bail!("generated catalog is stale: {}", path.display());
        }
    }
    if !options.check {
        for (path, content) in outputs {
            if std::fs::read_to_string(&path).ok().as_ref() != Some(&content) {
                std::fs::write(path, content)?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
fn common_ref(name: &str) -> Value {
    json!({"$ref":format!("{COMMON_1}#/$defs/{name}")})
}

#[cfg(test)]
#[path = "../tests/catalog/resources.rs"]
mod resource_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reject_legacy_catalog_before_generation() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("catalog.json");
        std::fs::write(
            temp.path().join("old.json"),
            r#"{"protocolVersion":"v0.9","catalogId":"urn:old","components":{}}"#,
        )
        .unwrap();
        std::fs::write(
            temp.path().join("common_types.json"),
            json!({"$id": COMMON_09, "$defs":{"ComponentId":{"type":"string"}}}).to_string(),
        )
        .unwrap();
        for (schema, expected) in [
            (json!({"$ref":"old.json"}), "protocolVersion"),
            (
                json!({"components":{"Badge":{"properties":{"child":{"$ref":"common_types.json#/$defs/ComponentId"}}}}}),
                COMMON_09,
            ),
            (json!({"protocolVersion":"v0.9"}), "protocolVersion"),
            (
                json!({"components":{"Badge":{"allOf":[{"$ref":format!("{COMMON_09}#/$defs/Checkable")}]}}}),
                COMMON_09,
            ),
        ] {
            std::fs::write(&path, schema.to_string()).unwrap();
            let error = resolve(&schema, &path).unwrap_err().to_string();
            assert!(error.contains(expected), "{error}");
        }
    }

    #[test]
    fn pointer_and_uri_references_use_the_target_resource_scope() {
        let mut catalog = json!({
            "$id": "https://example.com/catalog.json",
            "$defs": {
                "library": {
                    "$id": "https://example.com/library.json",
                    "$defs": {
                        "Text": {"type":"string"},
                        "DynamicString": {"properties":{"path":{"$ref":"#/$defs/Text"}}}
                    }
                }
            },
            "properties": {"label":{"$ref":"#/$defs/library/$defs/DynamicString"}}
        });
        let path = Path::new("input.json");
        let check = |catalog: &Value| {
            let resolved = resolve(catalog, path).unwrap();
            assert_eq!(
                resolved["properties"]["label"]["properties"]["path"]["type"],
                "string"
            );
        };
        check(&catalog);
        catalog["$defs"]["Text"] = json!({"type":"number"});
        check(&catalog);
        catalog["properties"]["label"]["$ref"] = json!("library.json#/$defs/DynamicString");
        check(&catalog);
        catalog["$defs"]["library"]["$id"] = json!("schemas/library.json");
        catalog["properties"]["label"]["$ref"] =
            json!("https://example.com/schemas/library.json#/$defs/DynamicString");
        check(&catalog);
        catalog["$id"] = json!("https://example.com");
        catalog["properties"]["label"]["$ref"] =
            json!("https://example.com#/$defs/library/$defs/DynamicString");
        check(&catalog);
    }

    #[test]
    fn nested_relative_resource_ids_use_the_catalog_file_as_base() {
        let input = json!({
            "$defs": {"bucket": {
                "$id": "schemas/bucket.json",
                "$defs": {"library": {"$id":"library.json","$defs":{"Text":{"type":"string"}}}}
            }},
            "properties":{"label":{"$ref":"schemas/library.json#/$defs/Text"}}
        });
        let resolved = resolve(&input, Path::new("input.json")).unwrap();
        assert_eq!(resolved["properties"]["label"]["type"], "string");
    }

    #[test]
    fn pointer_into_bundled_common_types_uses_the_resource_fragment() {
        let input = json!({
            "$defs": {"common":{"$id": COMMON_1, "$defs":{"Child":{"type":"string"}}}},
            "properties": {"target":{"$ref":"#/$defs/common/$defs/Child"}}
        });
        let resolved = resolve(&input, Path::new("input.json")).unwrap();
        assert_eq!(resolved["properties"]["target"], common_ref("Child"));
    }

    #[test]
    fn vendored_common_types_keep_their_symbolic_roles() {
        let dir = tempfile::tempdir().unwrap();
        let id = "https://a2ui.org/specification/v1_0/common_types.json";
        let common = json!({"$id":id,"$defs":{
            "Child":{"$ref":"#/$defs/ComponentId"},
            "ComponentId":{"type":"string"},
            "DataBinding":{"type":"object"}
        }});
        std::fs::write(dir.path().join("vendored.json"), common.to_string()).unwrap();
        let catalog = json!({"$id":"https://example.com/products.json","$defs":{"Child":{"type":"string"}},"components":{
            "Panel":{"properties":{
                "target":{"$ref":"vendored.json#/$defs/Child"},
                "mode":{"oneOf":[{"enum":["on","off"]},{"$ref":"vendored.json#/$defs/DataBinding"}]},
                "caption":{"$ref":"vendored.json#/$defs/DataBinding","properties":{"@path":{"enum":["/title","/name"]}}},
                "required":{"$ref":"vendored.json#/$defs/DataBinding","required":["@path"],"properties":{"@path":{"enum":["/title","/name"]}}},
                "absolute":{"$ref":"https://example.com/products.json#/$defs/Child"},
                "plain":{"$ref":"#/$defs/Child"}
            }}
        }});
        let path = dir.path().join("catalog.json");
        let resolved = resolve(&catalog, &path).unwrap();
        let props = &resolved["components"]["Panel"]["properties"];
        assert_eq!(props["absolute"], props["plain"]);
        assert_eq!(
            ty(&props["caption"], Language::Ts).unwrap(),
            r#"ExpressionChoice<DataBinding & ({ "path"?: "/title" | "/name" })>"#
        );
        assert_eq!(
            ty(&props["required"], Language::Ts).unwrap(),
            r#"ExpressionChoice<DataBinding & ({ "path": "/title" | "/name" })>"#
        );
        let m = model(resolved, None, String::new()).unwrap();
        for lang in [Language::Ts, Language::Py, Language::Rs] {
            let code = render(&m, lang).unwrap();
            assert!(code.contains(r#""target", "child""#), "{code}");
            assert!(code.contains(r#""mode", "binding-value""#), "{code}");
            assert!(code.contains(r#""caption", "binding""#), "{code}");
            assert!(!code.contains(r#""plain", "child""#), "{code}");
            assert!(!code.contains(r#""absolute", "child""#), "{code}");
        }
    }

    #[test]
    fn expression_fields_keep_constraints_from_dictionary_layers() {
        let schema = json!({"allOf":[
            common_ref("DataBinding"),
            {"type":"object","additionalProperties":{"enum":["/title"]}}
        ]});
        let kind = ty(&schema, Language::Ts).unwrap();
        assert!(kind.contains(r#""path"?: "/title""#), "{kind}");
        let mut sites = Sites::new();
        wire_sites(&schema, "info", &mut sites).unwrap();
        assert_eq!(sites["info"], "binding");
    }

    #[test]
    fn generated_bindings_preserve_nullable_and_nested_roles() {
        let binding = common_ref("DataBinding");
        let patterned = json!({"allOf":[binding,{
            "type":"object",
            "patternProperties":{"^@path$":{"enum":["/ok"]}},
            "additionalProperties":{"enum":["/bad"]}
        }]});
        let kind = ty(&patterned, Language::Ts).unwrap();
        assert!(kind.contains(r#""path"?: "/ok""#), "{kind}");

        let catalog = json!({"$id":"urn:probe","components":{
            "Panel":{"properties":{
                "nullable":{"anyOf":[binding,{"type":"null"}]},
                "wrapped":{"allOf":[
                    common_ref("DynamicValue"),
                    {"type":"object","required":["@call"],"properties":{
                        "args":{"type":"object","properties":{"query":binding}}
                    }}
                ]}
            }}
        }});
        let m = model(catalog, None, String::new()).unwrap();
        let source = render(&m, Language::Ts).unwrap();
        assert!(
            source.contains(r#""nullable", "nullable-binding""#),
            "{source}"
        );
        assert!(
            source.contains(r#""wrapped.args.query", "binding""#),
            "{source}"
        );
    }

    #[test]
    fn unions_can_dispatch_by_array_or_object_shape() {
        let child = common_ref("Child");
        let array = json!({"type":"array","items":child});
        let object = json!({"type":"object","properties":{"componentId":child,"path":{"type":"string"}},"required":["componentId","path"]});
        let mut extra_items = object.clone();
        extra_items["items"] = child.clone();
        for schema in [&object, &extra_items] {
            let mut standalone = Sites::new();
            wire_sites(schema, "value", &mut standalone).unwrap();
            assert_eq!(
                standalone,
                Sites::from([("value.componentId".into(), "child")])
            );
        }
        for keyword in ["oneOf", "anyOf"] {
            for branches in [
                json!([array, object]),
                json!([array, {"type":"object","properties":object["properties"],"allOf":[{"required":["componentId"]},{"required":["path"]}]}]),
                json!([object, array]),
                json!([object, {"type":"boolean"}, array]),
                json!([array,{keyword:[object,{"type":"boolean"}]}]),
                json!([{keyword:[array,{"type":"boolean"}]},object]),
                json!([{"enum":[true, false]}, array, object]),
            ] {
                let mut sites = Sites::new();
                wire_sites(&json!({keyword:branches}), "value", &mut sites).unwrap();
                assert_eq!(sites, Sites::from([("value".into(), "children")]));
            }
            let narrowed = json!({"type":"object",keyword:[array,object]});
            let mut adjacent = common_ref("ChildList");
            adjacent[keyword] = json!([array,{"type":"object","properties":{"componentId":child}}]);
            for schema in [
                narrowed.clone(),
                json!({keyword:[narrowed,{"type":"boolean"}]}),
                adjacent,
            ] {
                let prop = Property::analyze("value".into(), schema.clone(), false, false).unwrap();
                assert_eq!(
                    prop.sites,
                    Sites::from([("value".into(), "children")]),
                    "{schema}"
                );
            }

            let mut nullable = object.clone();
            nullable["properties"]["path"] = json!({keyword:[{"type":"string"},{"enum":[null]}]});
            assert!(
                wire_sites(
                    &json!({keyword:[array,nullable]}),
                    "value",
                    &mut Sites::new()
                )
                .is_err()
            );

            let fields = json!({keyword:[array,{"type":"object","required":["componentId"],"properties":{"componentId":child,"path":{"type":"string"},"label":{"type":"string"}}}]});
            for (a, b) in [("path", "label"), ("label", "path")] {
                let guards = json!({keyword:[{"type":"array"},{"type":"object","required":[a]},{"type":"object","required":[b]}]});
                for parts in [json!([guards, fields]), json!([fields, guards])] {
                    assert!(
                        wire_sites(&json!({"allOf":parts}), "value", &mut Sites::new()).is_err()
                    );
                }
            }
            let reference = json!({"type":"object","properties":{"componentId":child},"required":["componentId"],"additionalProperties":false});
            for branches in [
                json!([array, reference, object]),
                json!([object, array, reference]),
                json!([array, {keyword:[reference,object]}]),
            ] {
                let result = wire_sites(&json!({keyword:branches}), "value", &mut Sites::new());
                assert!(
                    result.is_err(),
                    "template scope depends on the order of {keyword}"
                );
            }
            let ambiguous =
                json!({keyword:[array,object,{"type":"array","items":{"type":"string"}}]});
            assert!(wire_sites(&ambiguous, "value", &mut Sites::new()).is_err());
            let root = json!({keyword:[array,{"type":"object","$ref":"https://a2ui.org/specification/v1_0/common_types.json#/$defs/DataBinding"}]});
            assert!(wire_sites(&root, "value", &mut Sites::new()).is_err());
        }
    }

    #[test]
    fn disjoint_branches_do_not_affect_types_or_conversions() {
        let child = common_ref("ComponentId");
        let array = json!({"type":"array","items":child});
        for other in [
            json!({"type":"string","allOf":[child]}),
            child,
            json!({"enum":["a"]}),
        ] {
            let schema = json!({"type":"array","anyOf":[array,other]});
            let mut sites = Sites::new();
            wire_sites(&schema, "value", &mut sites).unwrap();
            assert_eq!(sites, Sites::from([("value.*".into(), "child")]));
            assert!(!ty(&schema, Language::Ts).unwrap().contains('|'));
        }
    }

    #[test]
    fn binding_unions_can_share_conversion_only_with_expression_records() {
        let value = common_ref("DynamicString");
        let binding = common_ref("DataBinding");
        for (child, role) in [(&value, "expression-value"), (&binding, "binding")] {
            let record = json!({"type":"object","required":["svgPath"],"properties":{"svgPath":child},"additionalProperties":false});
            for pair in [
                json!([binding, record]),
                json!([record, binding]),
                json!([record, {"allOf":[binding]}]),
                json!([binding, common_ref("FunctionCall"), record]),
                json!([{"oneOf":[binding, common_ref("FunctionCall")]}, record]),
            ] {
                for keyword in ["oneOf", "anyOf"] {
                    let mut sites = Sites::new();
                    wire_sites(&json!({keyword:pair}), "name", &mut sites).unwrap();
                    assert_eq!(
                        sites,
                        Sites::from([
                            ("name".into(), "expression"),
                            ("name.~4.svgPath".into(), role)
                        ])
                    );
                }
            }
        }
        for ambiguous in [
            json!({"type":"object","required":["path"],"properties":{"path":value},"additionalProperties":false}),
            json!({"type":"object","required":["svgPath"],"properties":{"svgPath":value,"data":{"type":"object"}},"additionalProperties":false}),
            json!({"type":"object","required":["svgPath"],"properties":{"svgPath":value}}),
            json!({"type":"object","required":["svgPath"],"properties":{"svgPath":value},"additionalProperties":true}),
            json!({"type":"object","required":["svgPath"],"properties":{"svgPath":value},"additionalProperties":{"type":"object"}}),
        ] {
            assert!(
                wire_sites(
                    &json!({"oneOf":[binding,ambiguous]}),
                    "name",
                    &mut Sites::new()
                )
                .is_err()
            );
        }
    }

    #[test]
    fn expression_roles_and_aliases_follow_their_enclosing_schema() {
        let field = |value: Value| {
            json!({"type":"object","required":["value"],"properties":{"value":value},
                "additionalProperties":false})
        };
        let bound = field(common_ref("DataBinding"));
        let called = field(common_ref("FunctionCall"));
        for pair in [json!([bound, called]), json!([called, bound])] {
            let mut sites = Sites::new();
            wire_sites(&json!({"allOf":[{"anyOf":pair},bound]}), "name", &mut sites).unwrap();
            assert_eq!(sites["name.value"], "binding");
            let nested = |schema: &Value| {
                json!({"type":"object","required":["info"],
                "properties":{"info":schema},"additionalProperties":false})
            };
            let nested_pair: Vec<_> = pair.as_array().unwrap().iter().map(nested).collect();
            let mut sites = Sites::new();
            wire_sites(
                &json!({"allOf":[{"anyOf":nested_pair},nested(&bound)]}),
                "name",
                &mut sites,
            )
            .unwrap();
            assert_eq!(sites["name.info.value"], "binding");
        }

        let aliases = json!({"type":"object","required":["@@x"],"properties":{"@@x":{"type":"string"}},
            "additionalProperties":common_ref("DataBinding")});
        for (schema, field) in [
            (
                json!({"type":"object","required":["info"],"properties":{"info":aliases},
                "additionalProperties":false}),
                "name.info",
            ),
            (json!({"type":"array","items":aliases}), "name.*"),
            (
                json!({"type":"object","additionalProperties":aliases}),
                "name.~3",
            ),
        ] {
            let mut sites = Sites::new();
            wire_sites(
                &json!({"allOf":[common_ref("DynamicValue"), schema]}),
                "name",
                &mut sites,
            )
            .unwrap();
            assert_eq!(sites[&format!("{field}.@x")], "literal");
            assert_eq!(sites[&format!("{field}.~3")], "binding");
        }
        let mut sites = Sites::new();
        wire_sites(&common_ref("Action"), "action", &mut sites).unwrap();
        assert_eq!(sites["action.functionCall"], "call");
        wire_sites(&common_ref("CheckRule"), "rule", &mut sites).unwrap();
        assert_eq!(sites["rule.condition"], "expression-object");
        assert_eq!(sites["rule.condition.~5"], "check-condition");
        let mut sites = Sites::new();
        wire_sites(
            &json!({"allOf":[common_ref("Action"),{"properties":{
                "functionCall":common_ref("FunctionCall")
            }}]}),
            "action",
            &mut sites,
        )
        .unwrap();
        assert_eq!(sites["action.functionCall"], "call");
        wire_sites(
            &json!({"allOf":[common_ref("CheckRule"),{"properties":{
                "condition":common_ref("DataBinding")
            }}]}),
            "rule",
            &mut sites,
        )
        .unwrap();
        assert_eq!(sites["rule.condition"], "binding");
    }

    #[test]
    fn expression_alternatives_respect_required_keys_and_outer_types() {
        let binding = common_ref("DataBinding");
        let call = common_ref("FunctionCall");
        for branches in [
            json!([binding, call]),
            json!([{"anyOf":[binding,
            {"type":"array","items":{"type":"string"}}]},call]),
        ] {
            let mut sites = Sites::new();
            wire_sites(
                &json!({"type":"object","anyOf":branches}),
                "value",
                &mut sites,
            )
            .unwrap();
            assert_eq!(sites["value"], "expression-object");
        }
        let mut sites = Sites::new();
        wire_sites(
            &json!({"allOf":[common_ref("DynamicString"),{
                "type":"object","required":["@path"],"properties":{"@path":{"enum":["/name"]}}
            }]}),
            "value",
            &mut sites,
        )
        .unwrap();
        assert_eq!(sites["value"], "binding");
        let mut sites = Sites::new();
        wire_sites(
            &json!({"anyOf":[binding,call],"required":["@path"],"properties":{"@path":{"enum":["/name"]}}}),
            "value",
            &mut sites,
        )
        .unwrap();
        assert_eq!(sites["value"], "binding");
    }

    #[test]
    fn unsupported_tuple_and_pattern_conversions_leave_all_outputs_untouched() {
        let temp = tempfile::tempdir().unwrap();
        let input = temp.path().join("input.json");
        let outputs = ["ts", "py", "rs"].map(|ext| temp.path().join(format!("out.{ext}")));
        let child = common_ref("Child");
        for (keyword, schema) in [
            (
                "prefixItems",
                json!({"type":"array","prefixItems":[{"type":"string"}],"items":child}),
            ),
            ("prefixItems", json!({"type":"array","prefixItems":[child]})),
            (
                "patternProperties",
                json!({"type":"object","patternProperties":{"^target_":child}}),
            ),
            (
                "patternProperties",
                json!({"type":"object","patternProperties":{"^target_":{"type":"array","items":child}}}),
            ),
        ] {
            let catalog = json!({"components":{"Card":{"properties":{"value":schema}}}});
            std::fs::write(&input, catalog.to_string()).unwrap();
            for path in &outputs {
                std::fs::write(path, "existing").unwrap();
            }
            let error = generate(Options {
                catalog: input.clone(),
                name: None,
                typescript: Some(outputs[0].clone()),
                python: Some(outputs[1].clone()),
                rust: Some(outputs[2].clone()),
                check: false,
            })
            .unwrap_err();
            let error = format!("{error:#}");
            assert!(
                error.contains("Card") && error.contains("value") && error.contains(keyword),
                "{error}"
            );
            for path in &outputs {
                assert_eq!(std::fs::read_to_string(path).unwrap(), "existing");
            }
        }
    }

    #[test]
    fn nested_unions_consider_all_layers_at_each_path() {
        let child = common_ref("ComponentId");
        let layer = |value: &Value| {
            json!({
                "items":value,
                "properties":{"nested":value},
                "additionalProperties":value,
            })
        };
        for keyword in ["anyOf", "oneOf"] {
            let union = layer(&json!({keyword:[{"type":"string"}, child]}));
            for fixed in [
                layer(&child),
                layer(&json!({"anyOf":[child,{"type":"null"}]})),
                layer(&json!({keyword:[{"type":"boolean"},child]})),
            ] {
                for layers in [json!([union, fixed]), json!([fixed, union])] {
                    let mut sites = Sites::new();
                    wire_sites(&json!({"allOf":layers}), "label", &mut sites).unwrap();
                    for field in ["label.*", "label.nested", "label.~3"] {
                        assert_eq!(sites[field], "child");
                    }
                }
            }
        }
    }

    #[test]
    fn generated_sites_must_be_reachable_and_constraints_use_wire_names() {
        let analyze = |schema| Property::analyze("item".into(), schema, false, false);
        for (schema, reason) in [
            (
                json!({"allOf":[common_ref("DynamicValue"),{"type":"array","items":common_ref("Child")}]}),
                "shadowed",
            ),
            (
                json!({"allOf":[common_ref("ComponentId"),{"enum":["x61"]}]}),
                "wire IDs",
            ),
            (
                json!({"allOf":[common_ref("ChildList"),{"type":"array","items":{"enum":["x61"]}}]}),
                "wire IDs",
            ),
            (
                json!({"allOf":[common_ref("ChildList"),{"type":"object","properties":{"componentId":{"enum":["x61"]}}}]}),
                "wire IDs",
            ),
            (
                json!({"allOf":[common_ref("ChildList"),{"type":"object","properties":{"path":{"type":"string"}},"additionalProperties":{"enum":["x61"]}}]}),
                "wire IDs",
            ),
            (
                json!({"allOf":[common_ref("DataBinding"),{"required":["path","@path"]}]}),
                "ambiguous SDK key",
            ),
        ] {
            assert!(analyze(schema).err().unwrap().to_string().contains(reason));
        }
        let binding = common_ref("DataBinding");
        for (schema, expected) in [
            (
                json!({"allOf":[binding,{"type":"object","additionalProperties":{"type":"boolean"},"properties":{"@path":{"anyOf":[{"enum":["/a"]},{"enum":["/b"]}]}}}]}),
                r#""path"?: "/a" | "/b""#,
            ),
            (
                json!({"allOf":[common_ref("ChildList"),{"type":"object","properties":{"componentId":{"type":"string"},"path":{"enum":["/rows"]}}}]}),
                r#""path"?: "/rows""#,
            ),
            (
                json!({"allOf":[common_ref("Action"),{"type":"object","properties":{"functionCall":{"type":"object","required":["@call"]}}}]}),
                r#""call": string"#,
            ),
            (
                json!({"anyOf":[binding,{"allOf":[{"type":"string"}]}],"properties":{"@path":{"enum":["/a"]}},"required":["@path"]}),
                r#"{ "path": "/a" } | string"#,
            ),
        ] {
            let output = analyze(schema).unwrap().kind.render(Language::Ts);
            assert!(output.contains(expected), "{output}");
        }
    }

    #[test]
    fn ambiguous_literal_arguments_cannot_be_round_tripped() {
        for file in [
            json!({"type":"object","required":["path"],"properties":{"path":{"type":"string"}}}),
            json!({"type":"object","properties":{"path":{"type":"string"}},"additionalProperties":false}),
            json!({"type":"object","required":["call","args"],"properties":{"call":{"type":"string"},"args":{"type":"object"}}}),
            json!({"type":"object","properties":{"call":{"type":"string"},"args":{"type":"object"}}}),
            json!({"type":"object","additionalProperties":{"type":"string"}}),
            json!({"type":"object","required":["call"],"properties":{"call":{"type":"string"}},"additionalProperties":{"type":"object"}}),
            json!({"type":"object","properties":{"@path":{"enum":["/abc"]}},"additionalProperties":false}),
            json!({"type":"object","properties":{"@call":{"enum":["fetch"]},"args":{"type":"object"}},"additionalProperties":false}),
            json!({"allOf":[
                {"anyOf":[{"type":"object","required":["call"],"properties":{"call":{"type":"string"}}},{"type":"string"}]},
                {"anyOf":[{"type":"object","required":["args","returnType"],"properties":{"args":{"type":"object"},"returnType":{"type":"number"}}},{"type":"string"}]}
            ]}),
            json!({"type":"object","required":["call","args","returnType","catalogId"],"properties":{"call":{"type":"string"},"args":{"type":"object"},"returnType":{"type":"number"},"catalogId":{"enum":[null]}},"additionalProperties":false}),
        ] {
            let schema = json!({"allOf":[common_ref("FunctionCall"),{"properties":{"args":{"properties":{"file":file}}}}]});
            let error = Property::analyze("item".into(), schema, false, false)
                .err()
                .unwrap();
            assert!(error.to_string().contains("ambiguous SDK key"));
        }

        let call = common_ref("FunctionCall");
        let binding = common_ref("DataBinding");
        let analyze = |schema| {
            Property::analyze("payload".into(), schema, false, false)
                .map(|p| p.kind.render(Language::Ts))
        };
        let file = json!({"type":"object","required":["path"],"properties":{"path":{"type":"string"}},"additionalProperties":false});
        for required in [json!(["@call", "args"]), json!(["@path"])] {
            let mut schema = common_ref("DynamicValue");
            schema["anyOf"] =
                json!([{"type":"object","required":required},{"type":"array","items":file}]);
            let error = analyze(schema).unwrap_err();
            assert!(
                error.to_string().contains("ambiguous SDK key path"),
                "{error:#}"
            );
        }
        for branches in [json!([binding, call]), json!([call, binding])] {
            let mut schema = common_ref("DynamicValue");
            schema["anyOf"] = branches.clone();
            schema["properties"] = json!({"args":file});
            assert!(analyze(schema).unwrap().contains("\"path\""));
            let schema = json!({"anyOf":branches,"properties":{"args":{"type":"object","properties":{"file":file}}}});
            let mut dynamic = schema.clone();
            dynamic["properties"]["args"]["properties"]["file"] = json!({"type":"object","required":["@path"],"properties":{"@path":{"type":"string"}},"additionalProperties":false});
            let output = analyze(dynamic).unwrap();
            assert!(
                output.contains("\"path\"") && !output.contains("@path"),
                "{output}"
            );
            let error = Property::analyze("payload".into(), schema, false, false)
                .err()
                .unwrap();
            assert!(
                error.to_string().contains("ambiguous SDK key path"),
                "{error:#}"
            );
        }

        let mut schema = common_ref("DynamicValue");
        schema["properties"] = json!({"@path":{"type":"string"},"@@path":{"type":"string"}});
        let error = Property::analyze("value".into(), schema, false, false)
            .err()
            .unwrap();
        assert!(
            error.to_string().contains("ambiguous SDK key @path"),
            "{error:#}"
        );
        for file in [
            json!({"type":"object","properties":{"path":{"type":"number"}}}),
            json!({"type":"object","properties":{"path":{"type":"string"}},"required":["other"]}),
            json!({"type":"object","properties":{"path":{"type":"string"},"title":{"type":"string"},"label":{"type":"string"}},"additionalProperties":false,"anyOf":[{"type":"object","required":["title"]},{"type":"object","required":["label"]}]}),
        ] {
            let schema = json!({"allOf":[common_ref("FunctionCall"),{"properties":{"args":{"properties":{"file":file}}}}]});
            Property::analyze("item".into(), schema, false, false).unwrap();
        }
    }

    #[test]
    fn named_call_can_alternate_with_literal_arrays() {
        let named = json!({"allOf": [common_ref("FunctionCall"),
            {"properties":{"@call":{"enum":["foo"]}}}]});
        let literals = json!({"type":"array", "items":{"type":"string"}});
        for alternatives in [json!([named, literals]), json!([literals, named])] {
            let decl =
                Property::analyze("value".into(), json!({"anyOf":alternatives}), false, false)
                    .unwrap();
            assert_eq!(decl.sites, Sites::from([("value".into(), "call-value")]));
        }
        for items in [common_ref("Child"), common_ref("DataBinding")] {
            let schema = json!({"anyOf":[named, {"type":"array","items":items}]});
            assert!(Property::analyze("value".into(), schema, false, false).is_err());
        }
    }

    #[test]
    fn known_call_constraints_keep_their_selector_beside_an_open_call() {
        let named = json!({"allOf": [common_ref("FunctionCall"), {"properties":{
            "@call":{"enum":["getIcon"]},
            "args":{"type":"object","properties":{"icon": common_ref("DataBinding")}}
        }}]});
        let patterned = |pattern: &str| json!({"allOf":[common_ref("FunctionCall"), {"properties":{"@call":{"pattern":pattern}}}]});
        let generic = json!({"oneOf":[patterned("^get(?!Icon)"),patterned("^getIcon")]});
        Property::analyze("content".into(), generic, false, false).unwrap();
        let mut open = named.clone();
        open["allOf"][1]["properties"]["@call"] = json!({"pattern":"^getIcon"});
        for (left, right) in [
            (named.clone(), common_ref("FunctionCall")),
            (named.clone(), patterned("^get")),
            (open, patterned("^getText")),
        ] {
            for branches in [json!([left, right]), json!([right, left])] {
                assert!(
                    Property::analyze("content".into(), json!({"oneOf":branches}), false, false)
                        .err()
                        .unwrap()
                        .to_string()
                        .contains("cannot select argument conversion")
                );
            }
        }
        {
            let generic = patterned("^getText");
            for alternatives in [json!([named, generic]), json!([generic, named])] {
                let decl = Property::analyze(
                    "content".into(),
                    json!({"oneOf":alternatives}),
                    false,
                    false,
                )
                .unwrap();
                assert_eq!(
                    decl.sites,
                    Sites::from([
                        ("content".into(), "call"),
                        ("content.~6.getIcon.args.icon".into(), "binding"),
                    ])
                );
            }
        }
    }

    #[test]
    fn string_const_and_singleton_enum_generate_the_same_call_discriminator() {
        let render = |selector: Value| {
            Property::analyze(
                "content".into(),
                json!({
                    "allOf":[common_ref("FunctionCall"), {"properties":{"@call":selector}}]
                }),
                false,
                false,
            )
            .unwrap()
            .kind
            .render(Language::Ts)
        };
        let literal = render(json!({"type":"string","const":"getIcon"}));
        assert!(literal.contains("\"getIcon\""), "{literal}");
        assert_eq!(literal, render(json!({"enum":["getIcon"]})));
    }

    #[test]
    fn nested_selectors_and_non_ascii_names_must_exclude_open_calls() {
        let named = |name: &str| {
            json!({"allOf":[common_ref("FunctionCall"),{"properties":{
                "@call":{"enum":[name]},"args":{"type":"object","properties":{"icon":common_ref("DataBinding")}}
            }}]})
        };
        let generic = |pattern: &str| json!({"allOf":[common_ref("FunctionCall"),{"properties":{"@call":{"pattern":pattern}}}]});
        let inner = json!({"oneOf":[named("getIcon"),named("getText")]});
        for schema in [
            json!({"oneOf":[inner,common_ref("FunctionCall")]}),
            json!({"oneOf":[{"oneOf":[named("getIcon"),generic("^other")]},common_ref("FunctionCall")]}),
            json!({"oneOf":[named("表示"),generic(r"^\W")]}),
        ] {
            let err = Property::analyze("content".into(), schema, false, false)
                .err()
                .unwrap();
            assert!(
                err.to_string()
                    .contains("cannot select argument conversion"),
                "{err:#}"
            );
        }
        Property::analyze(
            "content".into(),
            json!({"oneOf":[inner,generic("^other")]}),
            false,
            false,
        )
        .unwrap();
    }

    #[test]
    fn patterned_call_arguments_cannot_become_global_validators() {
        let call = |name: Value, arg: &str| {
            json!({"allOf":[common_ref("FunctionCall"),
                {"properties":{"@call":name,"args":{"type":"object","properties": {
                    arg:common_ref("DataBinding")
                }}}}
            ]})
        };
        let named = call(json!({"enum":["getIcon"]}), "icon");
        for name in [json!({"pattern":"^getText"}), json!({"type":"string"})] {
            let unrelated = call(name.clone(), "title");
            let choice = json!({"oneOf":[named, unrelated]});
            let error = Property::analyze("content".into(), choice, false, false)
                .err()
                .expect("a branch-local validator needs a selector");
            assert!(
                error
                    .to_string()
                    .contains("cannot select argument conversion"),
                "{error:#}"
            );
            let shared = call(name, "icon");
            let choice = json!({"oneOf":[named, shared]});
            let property = Property::analyze("content".into(), choice, false, false).unwrap();
            assert_eq!(property.sites["content.args.icon"], "binding");
        }
    }

    #[test]
    fn named_call_cannot_hide_a_child_conversion() {
        let call = json!({"allOf": [
            common_ref("FunctionCall"),
            {"properties": {"@call": {"enum": ["getText"]}}}
        ]});
        for keyword in ["anyOf", "oneOf"] {
            for branches in [
                json!([common_ref("Child"), call]),
                json!([call, common_ref("Child")]),
            ] {
                let error =
                    Property::analyze("content".into(), json!({keyword: branches}), false, false)
                        .err()
                        .expect("a child and a named call require incompatible conversions");
                assert!(error.to_string().contains("ambiguous"), "{error:#}");
            }
        }
    }

    #[test]
    fn only_string_literals_overlap_child_ids() {
        let child = common_ref("ComponentId");
        for keyword in ["anyOf", "oneOf"] {
            for literal in [
                json!({"type":"boolean"}),
                json!({"type":"integer"}),
                json!({"type":"number"}),
                json!({"allOf":[{"type":"number"}]}),
                json!({"enum":[false,1,null]}),
            ] {
                for pair in [json!([literal, child]), json!([child, literal])] {
                    let mut sites = Sites::new();
                    wire_sites(&json!({keyword:pair}), "target", &mut sites).unwrap();
                    assert_eq!(sites["target"], "child");
                }
            }
            let overlap = json!({keyword:[child,{"enum":[false,"a"]}]});
            assert!(wire_sites(&overlap, "target", &mut Sites::new()).is_err());
        }
    }

    #[test]
    fn nullable_wire_roles_and_explicit_v1_data_survive_generation() {
        let catalog = model(
            json!({"protocolVersion":"1.0","components":{"Badge":{"properties":{
                "id":{"type":"string"}, "component":{"type":"string"},
                "metadata":{"type":"string"}, "catalogId":{"type":"string"},
                "target":{"oneOf":[common_ref("ComponentId"),{"enum":[null]}]},
                "caption":{"anyOf":[{"enum":[null]},common_ref("DynamicString")]}
            }}}}),
            None,
            String::new(),
        )
        .unwrap();
        for lang in [Language::Ts, Language::Rs, Language::Py] {
            let code = render(&catalog, lang).unwrap();
            for (name, role) in [
                ("target", "child"),
                ("caption", "expression-value"),
                ("metadata", "literal"),
                ("catalogId", "literal"),
            ] {
                assert!(code.contains(&format!(r#""{name}", "{role}""#)), "{code}");
            }
        }
        for keyword in ["anyOf", "oneOf"] {
            let schema = json!({keyword:[common_ref("ComponentId"),{"type":"string"}]});
            let error = wire_sites(&schema, "target", &mut Sites::new())
                .unwrap_err()
                .to_string();
            assert!(
                error.contains("target") && error.contains(keyword),
                "{error}"
            );
        }
    }

    #[test]
    fn compatible_unions_keep_only_required_conversions() {
        // Only object branches constrain adjacent dynamic fields.
        let mut schema = common_ref("DynamicValue");
        schema["anyOf"] = json!([{"type":"string"},{"type":"object","required":["@call","args"]}]);
        schema["properties"] =
            json!({"@call":{"type":"string","enum":["getTitle"]},"args":{"type":"object"}});
        let code = ty(&schema, Language::Ts).unwrap();
        assert!(
            code.contains("getTitle") && !code.contains("@call"),
            "{code}"
        );
        schema["anyOf"]
            .as_array_mut()
            .unwrap()
            .push(json!({"type":"object","required":["other"]}));
        assert!(ty(&schema, Language::Ts).is_err());

        let mut mixed = common_ref("DynamicValue");
        mixed["type"] = json!("object");
        mixed["properties"] =
            json!({"@call":{"type":"string"},"@path":{"type":"string"},"args":{"type":"object"}});
        for required in [json!(["@call"]), json!(["@call", "args"])] {
            mixed["oneOf"] = json!([{"required":["@path"]},{"required":required}]);
            let output = Property::analyze("payload".into(), mixed.clone(), false, false)
                .unwrap()
                .kind
                .render(Language::Ts);
            assert!(
                output.contains("\"path\"")
                    && output.contains("\"call\"")
                    && !output.contains('@')
                    && output.contains("\"args\":"),
                "{output}"
            );
        }
        let mut constrained = common_ref("DynamicValue");
        constrained["type"] = json!("object");
        constrained["oneOf"] = json!([common_ref("DataBinding"),{"type":"object","properties":{"label":{"type":"string"}},"required":["label"],"additionalProperties":false}]);
        constrained["properties"] = json!({"@path":{"enum":["/name"]}});
        let output = Property::analyze("payload".into(), constrained.clone(), false, false)
            .unwrap()
            .kind
            .render(Language::Ts);
        assert!(
            output.contains("\"path\"?: \"/name\"") && !output.contains("@path"),
            "{output}"
        );
        constrained["oneOf"][1]["additionalProperties"] = json!(true);
        assert!(ty(&constrained, Language::Ts).is_err());

        let string = json!({"type":"string"});
        let binding = common_ref("DataBinding");
        let map = json!({"type":"object","additionalProperties": string});
        let child = common_ref("ComponentId");
        for keyword in ["anyOf", "oneOf"] {
            for pair in [json!([string, binding]), json!([binding, string])] {
                let mut sites = Sites::new();
                wire_sites(&json!({keyword:pair}), "label", &mut sites).unwrap();
                assert_eq!(sites["label"], "binding-value");
            }
            for pair in [
                json!([string, map]),
                json!([map, string]),
                json!([{"type":"object"},map]),
            ] {
                let mut sites = Sites::new();
                wire_sites(&json!({keyword:pair}), "label", &mut sites).unwrap();
                assert!(sites.values().all(|s| *s == "literal"));
            }
            // Sibling constraints supply the same role in both branches.
            let mut sites = Sites::new();
            wire_sites(
                &json!({"allOf":[{keyword:[string,child]},child]}),
                "target",
                &mut sites,
            )
            .unwrap();
            assert_eq!(sites["target"], "child");
            let typed = json!({"additionalProperties":child});
            let except = json!({"additionalProperties":child,"properties":{"keep":string}});
            assert!(
                wire_sites(&json!({keyword:[typed,except]}), "label", &mut Sites::new()).is_err()
            );
        }
    }

    #[test]
    fn component_dictionary_and_action_constraints_reach_generated_sites() {
        let schema = json!({"protocolVersion":"1.0","components":{
            "Badge":{"allOf":[
                {"properties":{"component":{},"id":{},"excluded":{"type":"string"}},
                "additionalProperties":common_ref("ComponentId")},
                {"properties":{"target":{"type":"string"}},"required":["another"]}
            ]},
            "Product":{"properties":{
                "label":{"anyOf":[{"type":"string"},{"type":"object","additionalProperties":{"type":"string"}}]},
                "value":{"oneOf":[{"type":"string"},common_ref("DataBinding")]},
                "action":{"allOf":[common_ref("Action"),{"type":"object","additionalProperties":{}}]}
            },"required":["accessibility","checks","metadata","catalogId"]}
        }});
        let m = model(schema, None, String::new()).unwrap();
        for lang in [Language::Ts, Language::Py, Language::Rs] {
            let code = render(&m, lang).unwrap();
            for field in ["target", "another"] {
                assert!(code.contains(&format!(r#""{field}", "child""#)), "{code}");
            }
            assert!(!code.contains(r#""excluded", "child""#));
            for field in [
                "accessibility",
                "checks",
                "metadata",
                "catalogId",
                "action.event",
            ] {
                assert!(code.contains(&format!(r#""{field}", "literal""#)), "{code}");
            }
            assert!(code.contains(r#""value", "binding-value""#));
        }
    }

    #[test]
    fn dictionary_sites_respect_aliases_constraints_and_patterns() {
        let child = json!({"type":"object","additionalProperties":common_ref("Child")});
        let strings = json!({"type":"object","properties":{"selected":{"type":"string"}},"additionalProperties":{"type":"string"},
            "patternProperties":{"^label_":{"type":"string"}}});
        let nullable = json!({"anyOf":[strings,{"enum":[null]}]});
        let same_roles = json!({"oneOf":[strings, strings, {"enum":[null]}]});
        for layers in [
            json!([child, strings]),
            json!([strings, child]),
            json!([child, nullable]),
            json!([same_roles, child]),
        ] {
            let mut sites = BTreeMap::new();
            wire_sites(&json!({"allOf":layers}), "byName", &mut sites).unwrap();
            assert_eq!(sites["byName.~3"], "child");
            assert_eq!(sites["byName.selected"], "child");
        }
        let mut patterned = child;
        patterned["patternProperties"] = json!({"^label_":{"type":"string"}});
        let error = model(
            json!({"components":{"Badge":{"properties":{"byName":patterned}}}}),
            None,
            String::new(),
        )
        .err()
        .expect("ambiguous conversions must fail before rendering")
        .to_string();
        assert!(
            error.contains("Badge")
                && error.contains("byName")
                && error.contains("patternProperties"),
            "{error}"
        );
    }
    #[test]
    fn generated_sites_distinguish_nested_roles_from_inline_envelopes() {
        let catalog = model(
            json!({"components": {
                "Badge": {"properties": {
                    "metadata": {"type":"string"},
                    "accessibility": {"type":"string"},
                    "checks": {"type":"string"},
                    "panels": {"type":"array","items":{"type":"object","properties":{
                        "child":common_ref("ComponentId"),
                        "title":common_ref("DynamicString")
                    }}},
                    "rule":common_ref("CheckRule"),
                    "caption":common_ref("AccessibilityAttributes"),
                    "byName":{"type":"object","properties":{"fixed":{"type":"string"}},"additionalProperties":common_ref("ComponentId")},
                    "action":common_ref("Action")
                }},
                "Inline": {"properties":{"id":{"type":"string"},"catalogId":{"type":"string"}}}
            }}),
            None,
            "hash".into(),
        )
        .unwrap();
        for lang in [Language::Rs, Language::Ts, Language::Py] {
            let code = render(&catalog, lang).unwrap();
            for path in [
                "rule.condition",
                "caption.label",
                "caption.description",
                "caption.hidden",
                "byName.~3",
                "byName.fixed",
                "panels.*.child",
                "panels.*.title",
                "action.event.context",
                "action.functionCall",
                "action.event.userMessage",
            ] {
                assert!(code.contains(path), "{code}");
            }
            for name in ["metadata", "accessibility", "checks"] {
                assert!(code.contains(&format!(r#""{name}", "literal""#)), "{code}");
            }
            assert!(!code.contains(r#""catalogId", "literal""#));
        }
    }
    #[test]
    fn rust_catalog_id_literals_compile_and_preserve_the_original_value() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("catalog.rs");
        let executable = temp.path().join("catalog");
        for key in ["catalogId", "$id"] {
            for id in [
                "urn:example:\0",
                "urn:example:\u{8}",
                "urn:example:\u{c}",
                "urn:example:\"\\\n\r\t\u{1}\u{1f}\u{2028}\u{2029}日本語",
            ] {
                let model = model(json!({key: id, "components": {}}), None, "hash".into()).unwrap();
                let generated = render(&model, Language::Rs).unwrap();
                let declaration = generated
                    .lines()
                    .find(|line| line.starts_with("pub const CATALOG_ID: &str = "))
                    .unwrap();
                // Compile the actual generated declaration without requiring
                // the unused SDK imports from this empty catalog.
                std::fs::write(
                    &source,
                    format!(
                        "{declaration}\nfn main() {{\n    use std::io::Write;\n    std::io::stdout().write_all(CATALOG_ID.as_bytes()).unwrap();\n}}\n"
                    ),
                )
                .unwrap();
                let output = std::process::Command::new("rustc")
                    .arg(&source)
                    .arg("-o")
                    .arg(&executable)
                    .output()
                    .unwrap();
                assert!(
                    output.status.success(),
                    "catalog ID {id:?}: {}",
                    String::from_utf8_lossy(&output.stderr)
                );
                let output = std::process::Command::new(&executable).output().unwrap();
                assert!(output.status.success());
                assert_eq!(output.stdout, id.as_bytes());
            }
        }
    }

    #[test]
    fn catalog_ids_cannot_end_generated_header_comments() {
        for key in ["catalogId", "$id"] {
            for (terminator, escaped) in [
                ("\n", "\\n"),
                ("\r", "\\r"),
                ("\r\n", "\\r\\n"),
                ("\u{2028}", "\\u2028"),
                ("\u{2029}", "\\u2029"),
            ] {
                let id = format!("demo{terminator}print(\"CATALOG_ID_EXECUTED\"){terminator}#");
                let model = model(
                    json!({key: id, "components": {}}),
                    Some("InjectionCatalog"),
                    "hash".into(),
                )
                .unwrap();
                for lang in [Language::Ts, Language::Py, Language::Rs] {
                    let output = render(&model, lang).unwrap();
                    let comment = if lang == Language::Py { "#" } else { "//" };
                    assert!(output.starts_with(&format!(
                        "{comment} Generated by omochi-ui from catalog demo{escaped}print(\"CATALOG_ID_EXECUTED\"){escaped}#\n{comment} Source SHA-256: hash\n"
                    )));
                    let literal = quote(&id);
                    let declaration = match lang {
                        Language::Ts => format!("{{ id: {literal}, name:"),
                        Language::Py => format!("Catalog(id={literal}, name="),
                        Language::Rs => format!("pub const CATALOG_ID: &str = {id:?};"),
                    };
                    assert!(output.contains(&declaration));
                }
            }
        }
    }

    #[test]
    fn builder_key_is_rejected_before_writing_any_output() {
        let temp = tempfile::tempdir().unwrap();
        let input = temp.path().join("input.json");
        let outputs = ["ts", "py", "rs"].map(|ext| temp.path().join(format!("catalog.{ext}")));
        for definition in [
            json!({"properties": {"key": {"type": "string"}}, "required": ["key"]}),
            json!({"properties": {"key": {"type": "string"}}}),
            json!({"required": ["key"]}),
        ] {
            std::fs::write(temp.path().join("definition.json"), definition.to_string()).unwrap();
            for schema in [
                definition.clone(),
                json!({"allOf": [{"allOf": [definition.clone()]}]}),
                json!({"$ref": "#/$defs/shortcut"}),
                json!({"allOf": [{"$ref": "definition.json"}]}),
            ] {
                std::fs::write(
                    &input,
                    json!({
                        "$defs": {"shortcut": definition},
                        "components": {"Shortcut": schema}
                    })
                    .to_string(),
                )
                .unwrap();
                for (typescript, python, language) in [
                    (true, false, "TypeScript"),
                    (false, true, "Python"),
                    (true, true, "TypeScript"),
                ] {
                    for check in [false, true] {
                        for existing in [false, true] {
                            for output in &outputs {
                                if existing {
                                    std::fs::write(output, "existing").unwrap();
                                } else if output.exists() {
                                    std::fs::remove_file(output).unwrap();
                                }
                            }
                            let error = generate(Options {
                                catalog: input.clone(),
                                name: None,
                                typescript: typescript.then(|| outputs[0].clone()),
                                python: python.then(|| outputs[1].clone()),
                                rust: Some(outputs[2].clone()),
                                check,
                            })
                            .unwrap_err()
                            .to_string();
                            assert!(
                                error.contains("component \"Shortcut\", property \"key\""),
                                "{error}"
                            );
                            assert!(
                                error.contains(&format!(
                                    "reserved for the {language} builder's node key"
                                )),
                                "{error}"
                            );
                            for output in &outputs {
                                if existing {
                                    assert_eq!(
                                        std::fs::read_to_string(output).unwrap(),
                                        "existing"
                                    );
                                } else {
                                    assert!(!output.exists());
                                }
                            }
                        }
                    }
                }
                generate(Options {
                    catalog: input.clone(),
                    name: None,
                    typescript: None,
                    python: None,
                    rust: Some(outputs[2].clone()),
                    check: false,
                })
                .unwrap();
            }
        }
    }

    #[test]
    fn unsupported_component_names_preserve_all_outputs() {
        let temp = tempfile::tempdir().unwrap();
        let input = temp.path().join("input.json");
        let outputs = ["ts", "py", "rs"].map(|ext| temp.path().join(format!("catalog.{ext}")));
        for name in [
            "custom-card",
            "",
            "1Card",
            "Card name",
            "Card\nName",
            "Card.Name",
            "カード",
            "__Private",
            "Component",
            "$Card",
            "Surface",
        ] {
            std::fs::write(
                &input,
                json!({"protocolVersion":"1.0","components": {name: {"properties": {"label": {"type": "string"}}}}})
                    .to_string(),
            )
            .unwrap();
            for output in &outputs {
                std::fs::write(output, "existing").unwrap();
            }
            let error = generate(Options {
                catalog: input.clone(),
                name: None,
                typescript: Some(outputs[0].clone()),
                python: Some(outputs[1].clone()),
                rust: Some(outputs[2].clone()),
                check: false,
            })
            .unwrap_err();
            let message = error.to_string();
            assert!(
                message.contains(&format!("component {name:?}")),
                "{message}"
            );
            for output in &outputs {
                assert_eq!(std::fs::read_to_string(output).unwrap(), "existing");
            }
        }
    }

    #[test]
    fn component_name_restrictions_follow_the_selected_language() {
        for (name, allowed) in [
            ("class", [true, true, true]),
            ("Self", [true, true, true]),
            ("_Badge", [true, true, true]),
            ("Card2", [true, true, true]),
            ("__Private", [true, false, true]),
            ("Component", [true, true, false]),
            ("$Card", [false, false, false]),
            ("Card$", [false, false, false]),
            ("Surface", [false, false, false]),
            ("custom-card", [false, false, false]),
        ] {
            let model = model(
                json!({"protocolVersion":"1.0","components": {name: {"properties": {"label": {"type": "string"}}}}}),
                None,
                "".into(),
            )
            .unwrap();
            for (lang, allowed) in [Language::Ts, Language::Py, Language::Rs]
                .into_iter()
                .zip(allowed)
            {
                assert_eq!(render(&model, lang).is_ok(), allowed, "{name}");
            }
        }
    }

    fn fixture() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/catalog")
    }
    #[test]
    fn reference_resolution_preserves_literal_json_data() {
        let literal = json!({
            "$ref": "missing.json",
            "properties": {"nested": {"$ref": "#/missing"}},
            "allOf": [{"$ref": "also-missing.json"}]
        });
        let document = json!({
            "$defs": {"text": {"type": "string"}},
            "default": literal,
            "examples": [literal],
            "enum": [literal],
            "const": literal,
            "x-extension": literal,
            "properties": {
                "default": {"$ref": "#/$defs/text", "default": literal},
                "examples": {"$ref": "#/$defs/text", "examples": [literal]},
                "$ref": {"$ref": "#/$defs/text"},
                "value": {"type": "object", "default": literal, "examples": [literal]}
            }
        });
        let resolved = resolve(&document, Path::new("input.json")).unwrap();
        for keyword in ["default", "examples", "enum", "const", "x-extension"] {
            assert_eq!(resolved[keyword], document[keyword], "{keyword}");
        }
        for name in ["default", "examples", "$ref"] {
            assert_eq!(resolved["properties"][name]["type"], "string", "{name}");
        }
        assert_eq!(resolved["properties"]["value"]["default"], literal);
        assert_eq!(
            resolved["properties"]["value"]["examples"],
            json!([literal])
        );
    }

    #[test]
    fn reference_resolution_visits_schema_positions() {
        let reference = json!({"$ref": "#/$defs/text"});
        let mut document = json!({"$defs": {"text": {"type": "string"}}});
        let maps = [
            "components",
            "definitions",
            "properties",
            "patternProperties",
            "dependentSchemas",
            "dependencies",
        ];
        let arrays = ["allOf", "anyOf", "oneOf", "prefixItems"];
        let singles = [
            "items",
            "additionalItems",
            "additionalProperties",
            "unevaluatedItems",
            "unevaluatedProperties",
            "contains",
            "propertyNames",
            "not",
            "if",
            "then",
            "else",
            "contentSchema",
        ];
        for keyword in maps {
            document[keyword] = json!({"default": reference});
        }
        for keyword in arrays {
            document[keyword] = json!([reference]);
        }
        for keyword in singles {
            document[keyword] = reference.clone();
        }
        document["dependencies"]["names"] = json!(["default", "examples"]);
        let resolved = resolve(&document, Path::new("input.json")).unwrap();
        for keyword in maps {
            assert_eq!(resolved[keyword]["default"]["type"], "string", "{keyword}");
        }
        for keyword in arrays {
            assert_eq!(resolved[keyword][0]["type"], "string", "{keyword}");
        }
        for keyword in singles {
            assert_eq!(resolved[keyword]["type"], "string", "{keyword}");
        }
        assert_eq!(
            resolved["dependencies"]["names"],
            json!(["default", "examples"])
        );
        document["items"] = json!([reference, false]);
        document["additionalProperties"] = json!(false);
        let resolved = resolve(&document, Path::new("input.json")).unwrap();
        assert_eq!(resolved["items"], json!([{"type": "string"}, false]));
        assert_eq!(resolved["additionalProperties"], false);
    }

    #[test]
    fn ordinary_conjunction_normalization_is_idempotent_and_keeps_enum_types_compact() {
        let fixture: Value = serde_json::from_str(include_str!(
            "../../../spec/fixtures/catalog-adjacent-constraints.json"
        ))
        .unwrap();
        for schema in fixture["components"]["Adjacent"]["properties"]
            .as_object()
            .unwrap()
            .values()
        {
            let normalized = normalize_conjunction(schema.clone(), None);
            assert_eq!(normalize_conjunction(normalized.clone(), None), normalized);
            for lang in [Language::Ts, Language::Py, Language::Rs] {
                assert_eq!(ty(schema, lang).unwrap(), ty(&normalized, lang).unwrap());
            }
        }
        assert_eq!(
            ty(
                &fixture["components"]["Adjacent"]["properties"]["choice"],
                Language::Ts
            )
            .unwrap(),
            r#"string & "allowed""#
        );
        assert_eq!(
            ty(
                &fixture["components"]["Adjacent"]["properties"]["details"],
                Language::Ts
            )
            .unwrap(),
            r#"{ "count": number } & { "label": string }"#
        );
        for schema in [
            json!({"type": "string", "enum": ["allowed"]}),
            json!({"type": "number", "enum": [1, 2.5]}),
            json!({"type": "integer", "enum": [1, 2]}),
            json!({"type": "boolean", "enum": [true, false]}),
            json!({"type": "null", "enum": [null]}),
        ] {
            assert_eq!(normalize_conjunction(schema.clone(), None), schema);
            for lang in [Language::Ts, Language::Py, Language::Rs] {
                assert_eq!(
                    ty(&schema, lang).unwrap(),
                    ty(&json!({"enum": schema["enum"]}), lang).unwrap()
                );
            }
        }
    }

    #[test]
    fn symbolic_reference_siblings_keep_constraints_and_normalize_idempotently() {
        let document: Value = serde_json::from_str(include_str!(
            "../../../spec/fixtures/catalog-symbolic-siblings.json"
        ))
        .unwrap();
        let resolved = resolve(&document, Path::new("input.json")).unwrap();
        let properties = &resolved["components"]["Symbolic"]["properties"];
        for schema in properties.as_object().unwrap().values() {
            let normalized = normalize_conjunction(schema.clone(), None);
            assert_eq!(normalize_conjunction(normalized.clone(), None), normalized);
            for lang in [Language::Ts, Language::Py, Language::Rs] {
                assert_eq!(ty(schema, lang).unwrap(), ty(&normalized, lang).unwrap());
            }
        }
        for name in ["label", "alias"] {
            assert_eq!(
                ty(&properties[name], Language::Ts).unwrap(),
                r#"DynamicString & "allowed""#
            );
            assert_eq!(ty(&properties[name], Language::Py).unwrap(), "Any");
            assert_eq!(ty(&properties[name], Language::Rs).unwrap(), "Value");
        }
        assert_eq!(
            ty(&properties["binding"], Language::Ts).unwrap(),
            r#"ExpressionChoice<DataBinding & { "path": "/allowed" }>"#
        );
        assert_eq!(
            ty(&properties["nested"], Language::Ts).unwrap(),
            r#"((DynamicString & "allowed")[])[]"#
        );
        assert_eq!(
            ty(&properties["nested"], Language::Rs).unwrap(),
            "Vec<Vec<Value>>"
        );
        assert_eq!(
            ty(&properties["plain"], Language::Ts).unwrap(),
            "ExpressionChoice<DynamicString>"
        );
    }

    #[test]
    fn reference_siblings_keep_constraints_and_their_own_document_scope() {
        let temp = tempfile::tempdir().unwrap();
        let external = temp.path().join("external");
        std::fs::create_dir(&external).unwrap();
        std::fs::write(temp.path().join("sibling.json"), r#"{"type":"boolean"}"#).unwrap();
        std::fs::write(external.join("target.json"), r#"{"type":"number"}"#).unwrap();
        std::fs::write(
            external.join("base.json"),
            json!({
                "$defs": {"choice": {"enum": ["a", "b"]}},
                "type": "object", "properties": {"value": {"$ref": "#/$defs/choice"}, "fromFile": {"$ref": "target.json"}},
                "required": ["value"]
            })
            .to_string(),
        )
        .unwrap();
        let document = json!({
            "$defs": {"choice": {"enum": ["b", "c"]}},
            "$ref": "external/base.json",
            "properties": {"value": {"$ref": "#/$defs/choice"}, "relative": {"$ref": "sibling.json"}},
            "required": ["other"]
        });
        let resolved = resolve(&document, &temp.path().join("input.json")).unwrap();
        assert_eq!(
            resolved["allOf"][0]["properties"]["value"]["enum"],
            json!(["a", "b"])
        );
        assert_eq!(
            resolved["allOf"][1]["properties"]["value"]["enum"],
            json!(["b", "c"])
        );
        assert_eq!(
            resolved["allOf"][0]["properties"]["fromFile"]["type"],
            "number"
        );
        assert_eq!(
            resolved["allOf"][1]["properties"]["relative"]["type"],
            "boolean"
        );
        let mut properties = Map::new();
        let mut required = BTreeSet::new();
        collect_component_properties(&resolved, &mut properties, &mut required).unwrap();
        assert_eq!(required, BTreeSet::from(["value".into(), "other".into()]));
        assert_eq!(
            ty(&properties["value"], Language::Ts).unwrap(),
            r#"("a" | "b") & ("b" | "c")"#
        );
    }

    #[test]
    fn reference_cycles_use_canonical_target_documents_and_fragments() {
        let temp = tempfile::tempdir().unwrap();
        let input = temp.path().join("input.json");
        let external = temp.path().join("external.json");
        std::fs::create_dir(temp.path().join("nested")).unwrap();
        for reference in [
            "#/$defs/value",
            "./input.json#/$defs/value",
            "nested/../input.json#/$defs/value",
            "external.json#/$defs/value",
        ] {
            let document = json!({"$defs": {"value": {"$ref": reference}}});
            std::fs::write(&input, document.to_string()).unwrap();
            std::fs::write(
                &external,
                r##"{"$defs":{"value":{"$ref":"./input.json#/$defs/value"}}}"##,
            )
            .unwrap();
            let error = resolve(&document, &input.canonicalize().unwrap()).unwrap_err();
            assert!(
                error.to_string().contains("circular schema reference"),
                "{reference}: {error}"
            );
        }
    }

    #[test]
    fn acyclic_reference_chains_still_enforce_the_depth_limit() {
        let temp = tempfile::tempdir().unwrap();
        for index in 0..130 {
            let document = if index == 129 {
                json!({"type": "string"})
            } else {
                json!({"$ref": format!("{}.json", index + 1)})
            };
            std::fs::write(
                temp.path().join(format!("{index}.json")),
                document.to_string(),
            )
            .unwrap();
        }
        let input = temp.path().join("0.json").canonicalize().unwrap();
        let document = serde_json::from_slice(&std::fs::read(&input).unwrap()).unwrap();
        let error = resolve(&document, &input).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("schema reference nesting exceeds 128"),
            "{error}"
        );
    }

    #[test]
    fn rejects_component_unions_with_context_before_writing_any_output() {
        let temp = tempfile::tempdir().unwrap();
        let input = temp.path().join("input.json");
        let ts = temp.path().join("catalog.ts");
        let py = temp.path().join("catalog.py");
        let rs = temp.path().join("catalog.rs");
        for keyword in ["anyOf", "oneOf"] {
            let union = json!({keyword: [
                {"type": "object", "properties": {"label": {"type": "string"}}, "required": ["label"]},
                {"type": "object", "properties": {"count": {"type": "number"}}, "required": ["count"]}
            ]});
            std::fs::write(temp.path().join("union.json"), union.to_string()).unwrap();
            for (schema, nested) in [
                (union.clone(), false),
                (
                    json!({"properties": {"shared": {"type": "boolean"}}, keyword: union[keyword]}),
                    false,
                ),
                (json!({"allOf": [{"allOf": [union]}]}), true),
                (json!({"$ref": "#/$defs/choice"}), false),
                (json!({"allOf": [{"$ref": "union.json"}]}), true),
                (
                    json!({"$ref": "#/$defs/base", keyword: union[keyword]}),
                    true,
                ),
            ] {
                let catalog = json!({
                    "$defs": {"choice": union, "base": {"type": "object"}},
                    "components": {"Choice": schema}
                });
                std::fs::write(&input, catalog.to_string()).unwrap();
                for output in [&ts, &py, &rs] {
                    std::fs::write(output, "existing").unwrap();
                }
                let error = generate(Options {
                    catalog: input.clone(),
                    name: None,
                    typescript: Some(ts.clone()),
                    python: Some(py.clone()),
                    rust: Some(rs.clone()),
                    check: false,
                })
                .unwrap_err();
                let message = format!("{error:#}");
                assert!(message.contains("component \"Choice\""), "{message}");
                assert!(
                    message.contains(&format!("unsupported component-level {keyword}")),
                    "{message}"
                );
                if nested {
                    assert!(message.contains("allOf["), "{message}");
                }
                for output in [&ts, &py, &rs] {
                    assert_eq!(std::fs::read_to_string(output).unwrap(), "existing");
                }
            }
        }
    }

    #[test]
    fn component_properties_still_support_unions_in_all_languages() {
        for keyword in ["anyOf", "oneOf"] {
            let union = json!({keyword: [{"type": "string"}, {"type": "number"}]});
            let catalog = json!({"components": {"Choice": {"allOf": [{"properties": {
                "value": union,
                "items": {"type": "array", "items": union},
                "details": {"type": "object", "properties": {"value": union}}
            }}]}}});
            let model = model(catalog, None, "".into()).unwrap();
            for (lang, expected) in [
                (Language::Ts, "string | number"),
                (Language::Py, "str | float"),
                (Language::Rs, "Value"),
            ] {
                assert_eq!(ty(&union, lang).unwrap(), expected);
                assert!(render(&model, lang).unwrap().contains(expected));
            }
        }
    }

    #[test]
    fn unsupported_reference_siblings_fail_before_writing() {
        let temp = tempfile::tempdir().unwrap();
        let input = temp.path().join("input.json");
        std::fs::write(
            &input,
            json!({
                "$defs": {"value": {"type": "string"}},
                "components": {"Bad": {"properties": {"value": {
                    "$ref": "#/$defs/value", "enum": [{"unsupported": true}]
                }}}}
            })
            .to_string(),
        )
        .unwrap();
        let ts = temp.path().join("catalog.ts");
        let py = temp.path().join("catalog.py");
        let rs = temp.path().join("catalog.rs");
        for output in [&ts, &py, &rs] {
            std::fs::write(output, "existing").unwrap();
        }
        let error = generate(Options {
            catalog: input,
            name: None,
            typescript: Some(ts.clone()),
            python: Some(py.clone()),
            rust: Some(rs.clone()),
            check: false,
        })
        .unwrap_err();
        assert!(error.to_string().contains("unsupported enum"));
        for output in [ts, py, rs] {
            assert_eq!(std::fs::read_to_string(output).unwrap(), "existing");
        }
    }

    #[test]
    fn reference_annotations_and_partial_constraints_remain_typable() {
        let string = json!({"type": "string"});
        assert_eq!(
            compose_reference(
                string.clone(),
                json!({"description": "label", "title": "Title", "default": "ok", "examples": ["ok"]})
            ),
            string
        );
        for (target, sibling, expected) in [
            (
                json!({"type": "object", "properties": {"value": {"type": "string"}}}),
                json!({"required": ["value"]}),
                r#"{ "value"?: string } & { "value": unknown }"#,
            ),
            (
                json!({"type": "array", "items": {"type": "string"}}),
                json!({"items": {"enum": ["b"]}}),
                r#"string[] & "b"[]"#,
            ),
            (
                json!({"type": "string"}),
                json!({"type": "number"}),
                "string & number",
            ),
            (
                json!({"allOf": [{"if": {}, "type": "string"}, {"type": "object", "properties": {"value": {"type": "string"}}}]}),
                json!({"required": ["value"]}),
                r#"{ "value"?: string } & { "value": unknown }"#,
            ),
        ] {
            assert_eq!(
                ty(&compose_reference(target, sibling), Language::Ts).unwrap(),
                expected
            );
        }
        // Null is not an unconstrained property schema; only absent definitions
        // in required-only constraints receive an unknown type.
        assert!(
            ty(
                &json!({"type": "object", "properties": {"bad": null}}),
                Language::Ts
            )
            .is_err()
        );
    }

    #[test]
    fn overlapping_properties_preserve_every_constraint_and_deduplicate_identical_schemas() {
        let first = json!({"enum": ["a", "b"]});
        let second = json!({"enum": ["b", "c"]});
        for layers in [vec![&first, &second], vec![&second, &first]] {
            let schema = json!({"properties": {"value": layers[0]}, "allOf": [
                {"properties": {"value": layers[1]}, "required": ["value"]},
                {"properties": {"value": layers[0]}}
            ]});
            let m = model(json!({"components": {"Overlap": schema}}), None, "".into()).unwrap();
            let prop = &m.components[0].properties[0];
            assert!(matches!(&prop.kind, Type::Intersection(parts) if parts.len() == 2));
            assert!(prop.required);
            assert_eq!(prop.kind.render(Language::Py), "Any");
            assert_eq!(prop.kind.render(Language::Rs), "Value");
        }
        let common = json!({"$ref": "https://a2ui.org/specification/v1_0/common_types.json#/$defs/Checkable"});
        let narrow = json!({"properties": {"isValid": {"enum": [true]}}});
        for layers in [json!([common, narrow]), json!([narrow, common])] {
            let mut properties = Map::new();
            collect_component_properties(
                &json!({"allOf": layers}),
                &mut properties,
                &mut BTreeSet::new(),
            )
            .unwrap();
            assert_eq!(properties["isValid"], json!({"enum": [true]}));
            assert!(properties.contains_key("@checks"));
            assert!(!properties.contains_key("validationErrors"));
        }
        let mut properties = Map::new();
        for _ in 0..3 {
            add_component_property(&mut properties, "value", first.clone());
        }
        assert_eq!(properties["value"], first);
    }
    #[test]
    fn python_allof_uses_evaluable_approximations_without_changing_other_languages() {
        let objects = json!({"allOf": [
            {"type": "object", "properties": {"label": {"type": "string"}}, "required": ["label"]},
            {"type": "object", "properties": {"enabled": {"type": "boolean"}}, "required": ["enabled"]}
        ]});
        assert_eq!(ty(&objects, Language::Py).unwrap(), "dict[str, Any]");
        assert_eq!(
            ty(&objects, Language::Ts).unwrap(),
            "{ \"label\": string } & { \"enabled\": boolean }"
        );
        assert_eq!(ty(&objects, Language::Rs).unwrap(), "Value");
        for (schema, expected) in [
            (json!({"allOf": [{"type": "string"}]}), "str"),
            (
                json!({"allOf": [{"type": "string"}, {"type": "string"}]}),
                "str",
            ),
            (
                json!({"allOf": [{"type": "string"}, {"enum": ["ready"]}]}),
                "Any",
            ),
            (
                json!({"allOf": [{"type": "string"}, {"type": "boolean"}]}),
                "Any",
            ),
            (json!({"allOf": []}), "Any"),
            (json!({"allOf": [{"if": {}, "then": {}}]}), "Any"),
            (
                json!({"allOf": [{"type": "string"}, {"if": {}, "then": {}}]}),
                "str",
            ),
            (
                json!({"anyOf": [{"allOf": []}, {"type": "string"}]}),
                "Any | str",
            ),
            (
                json!({"type": "array", "items": {"allOf": []}}),
                "list[Any]",
            ),
        ] {
            assert_eq!(ty(&schema, Language::Py).unwrap(), expected, "{schema}");
        }
        assert_eq!(ty(&json!({"allOf": [{}]}), Language::Py).unwrap(), "Any");
        // Boolean schemas and unsupported constraints still fail explicitly.
        for schema in [json!({"allOf": [true]}), json!({"minimum": 1})] {
            assert!(ty(&schema, Language::Py).is_err());
        }
    }
    #[test]
    fn typescript_imports_use_rendered_symbols_instead_of_literal_text() {
        let reference = |name: &str| json!({"$ref": format!("https://a2ui.org/specification/v1_0/common_types.json#/$defs/{name}")});
        for (schema, expected) in [
            (
                reference("DynamicStringList"),
                "CatalogDefinition, DynamicStringList",
            ),
            (
                json!({"type": "object", "properties": {
                    "DynamicString": {"enum": ["DynamicBoolean", "\\\"DynamicValue", "\\", "\"FunctionCall\""]},
                    "values": {"type": "array", "items": reference("DynamicNumber")}
                }}),
                "CatalogDefinition, DynamicNumber",
            ),
            (
                json!({"enum": ["DynamicString", "DynamicStringList"]}),
                "CatalogDefinition",
            ),
            (json!({}), "CatalogDefinition"),
        ] {
            let model = model(
                json!({"components": {"CheckRule": {"properties": {
                    "DataBinding": schema
                }}}}),
                None,
                "".into(),
            )
            .unwrap();
            let output = render(&model, Language::Ts).unwrap();
            assert_eq!(
                output.lines().find(|line| line.starts_with("import type")),
                Some(format!("import type {{ {expected} }} from '@omochi-ui/sdk'").as_str())
            );
        }
    }

    #[test]
    fn typescript_allof_without_unconditional_layers_uses_unknown() {
        let conditional = json!({"allOf": [{"if": {"type": "string"}, "then": {"minLength": 1}}]});
        for schema in [json!({"allOf": []}), conditional.clone()] {
            assert_eq!(ty(&schema, Language::Ts).unwrap(), "unknown");
            assert_eq!(ty(&schema, Language::Py).unwrap(), "Any");
            assert_eq!(ty(&schema, Language::Rs).unwrap(), "Value");
        }
        for (schema, expected) in [
            (json!({"type": "array", "items": conditional}), "unknown[]"),
            (
                json!({"anyOf": [conditional, {"type": "string"}]}),
                "unknown | string",
            ),
            (
                json!({"allOf": [conditional, {"type": "string"}]}),
                "unknown & string",
            ),
        ] {
            assert_eq!(ty(&schema, Language::Ts).unwrap(), expected);
        }
    }
    #[test]
    fn matches_legacy_outputs_and_check_never_overwrites_stale_files() {
        let temp = tempfile::tempdir().unwrap();
        let options = |check| Options {
            catalog: fixture().join("catalog.json"),
            name: None,
            typescript: Some(temp.path().join("catalog.ts")),
            python: Some(temp.path().join("catalog.py")),
            rust: Some(temp.path().join("catalog.rs")),
            check,
        };
        generate(options(false)).unwrap();
        for extension in ["ts", "py", "rs"] {
            assert_eq!(
                std::fs::read_to_string(temp.path().join(format!("catalog.{extension}"))).unwrap(),
                std::fs::read_to_string(fixture().join(format!("expected.{extension}"))).unwrap()
            );
        }
        generate(options(true)).unwrap();
        std::fs::write(temp.path().join("catalog.py"), "user edit").unwrap();
        assert!(
            generate(options(true))
                .unwrap_err()
                .to_string()
                .contains("stale")
        );
        assert_eq!(
            std::fs::read_to_string(temp.path().join("catalog.py")).unwrap(),
            "user edit"
        );
    }
    #[test]
    fn rejects_cycles_missing_fragments_and_unsupported_types_without_partial_writes() {
        let temp = tempfile::tempdir().unwrap();
        for source in [
            json!({"components":{"Bad":{"$ref":"#/components/Bad"}}}),
            json!({"components":{"Bad":{"$ref":"#/missing"}}}),
            json!({"components":{"Bad":{"properties":{"label":{"$ref":"https://example.com/missing.json#/$defs/DynamicString"}}}}}),
            json!({"components":{"Bad":{"properties":{"label":{"$ref":"https://a2ui.org/specification/v1_0/common_types.json#/$defs/user/DynamicString"}}}}}),
            json!({"components":{"Bad":{"properties":{"x":{"type":"null"}}}}}),
        ] {
            let path = temp.path().join("input.json");
            std::fs::write(&path, source.to_string()).unwrap();
            let output = temp.path().join("output.ts");
            std::fs::write(&output, "existing").unwrap();
            assert!(
                generate(Options {
                    catalog: path,
                    name: None,
                    typescript: Some(output.clone()),
                    python: None,
                    rust: None,
                    check: false
                })
                .is_err()
            );
            assert_eq!(std::fs::read_to_string(output).unwrap(), "existing");
        }
    }

    #[test]
    fn rejects_non_scalar_and_empty_enums_before_writing_any_language() {
        let temp = tempfile::tempdir().unwrap();
        for invalid in [json!([]), json!([{}]), json!([[1]]), json!(true)] {
            for schema in [
                json!({"enum": invalid}),
                json!({"type": "array", "items": {"enum": invalid}}),
                json!({"anyOf": [{"enum": invalid}, {"type": "string"}]}),
                json!({"type": "object", "properties": {"nested": {"enum": invalid}}}),
            ] {
                let input = temp.path().join("input.json");
                std::fs::write(
                    &input,
                    json!({"components": {"Bad": {"properties": {"value": schema}}}}).to_string(),
                )
                .unwrap();
                for lang in [Language::Ts, Language::Py, Language::Rs] {
                    let output = temp.path().join("output");
                    std::fs::write(&output, "existing").unwrap();
                    let error = generate(Options {
                        catalog: input.clone(),
                        name: None,
                        check: false,
                        typescript: (lang == Language::Ts).then(|| output.clone()),
                        python: (lang == Language::Py).then(|| output.clone()),
                        rust: (lang == Language::Rs).then(|| output.clone()),
                    })
                    .unwrap_err();
                    assert!(error.to_string().contains("unsupported enum"), "{error}");
                    assert_eq!(std::fs::read_to_string(output).unwrap(), "existing");
                }
            }
        }
    }

    #[test]
    fn rejects_unrepresentable_rust_enum_property_names() {
        for name in ["123", "日本語"] {
            let catalog = model(
                json!({"components": {"Panel": {"properties": {
                    name: {"enum": ["a", "b"]}
                }}}}),
                None,
                String::new(),
            )
            .unwrap();
            let error = render(&catalog, Language::Rs).unwrap_err();
            assert!(format!("{error:#}").contains("cannot be represented"));
        }
    }

    #[test]
    fn rejects_invalid_or_colliding_rust_fields_before_writing_any_language() {
        let temp = tempfile::tempdir().unwrap();
        for (names, message) in [
            (vec!["dataKey", "data_key"], "collides"),
            (vec!["self", "self_"], "collides"),
            (vec!["123key"], "cannot be represented"),
            (vec![""], "cannot be represented"),
            (vec!["_"], "cannot be represented"),
        ] {
            let properties: Map<_, _> = names
                .iter()
                .map(|name| ((*name).to_owned(), json!({"type": "string"})))
                .collect();
            let input = temp.path().join("input.json");
            std::fs::write(
                &input,
                json!({"components": {"Bad": {"properties": properties}}}).to_string(),
            )
            .unwrap();
            let ts = temp.path().join("catalog.ts");
            let rs = temp.path().join("catalog.rs");
            for output in [&ts, &rs] {
                std::fs::write(output, "existing").unwrap();
            }
            let error = generate(Options {
                catalog: input,
                name: None,
                typescript: Some(ts.clone()),
                python: None,
                rust: Some(rs.clone()),
                check: false,
            })
            .unwrap_err();
            assert!(format!("{error:#}").contains(message), "{error:#}");
            for output in [ts, rs] {
                assert_eq!(std::fs::read_to_string(output).unwrap(), "existing");
            }
        }
    }
}
