//! Resolve the constraints on one SDK value before choosing an output language.
use super::*;
use std::rc::Rc;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Expression {
    Binding,
    Call,
    BindingOrCall,
}

impl Expression {
    fn keys(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Self::Binding => &[("@path", "path")],
            Self::Call => &[("@call", "call")],
            Self::BindingOrCall => &[("@path", "path"), ("@call", "call")],
        }
    }
}

// Possible non-null JSON shapes. Nullability is tracked separately so it
// cannot make two otherwise disjoint wire conversions overlap.
pub(super) type Kinds = u8;
pub(super) const OBJECT: Kinds = 1;
pub(super) const ARRAY: Kinds = 2;
pub(super) const STRING: Kinds = 4;
const NUMBER: Kinds = 8;
const BOOLEAN: Kinds = 16;
pub(super) const ALL: Kinds = OBJECT | ARRAY | STRING | NUMBER | BOOLEAN;

fn layer_kinds(schema: &Value) -> Kinds {
    if schema.get("if").is_some() || schema.get("then").is_some() {
        return ALL;
    }
    let explicit = match schema["type"].as_str() {
        Some("object") => OBJECT,
        Some("array") => ARRAY,
        Some("string") => STRING,
        Some("integer" | "number") => NUMBER,
        Some("boolean") => BOOLEAN,
        Some("null") => 0,
        _ => ALL,
    };
    let common = match schema["$ref"].as_str().and_then(common_name) {
        Some("ComponentId" | "Child") => STRING,
        Some("ChildList" | "DynamicStringList") => ARRAY | OBJECT,
        Some(
            "DataBinding" | "FunctionCall" | "AccessibilityAttributes" | "CheckRule" | "Action",
        ) => OBJECT,
        Some("DynamicString") => STRING | OBJECT,
        Some("DynamicNumber") => NUMBER | OBJECT,
        Some("DynamicBoolean") => BOOLEAN | OBJECT,
        _ => ALL,
    };
    let values = schema["enum"].as_array().map_or(ALL, |values| {
        values.iter().fold(0, |kinds, value| {
            kinds
                | match value {
                    Value::Null => 0,
                    Value::String(_) => STRING,
                    Value::Number(_) => NUMBER,
                    Value::Bool(_) => BOOLEAN,
                    Value::Object(_) => OBJECT,
                    Value::Array(_) => ARRAY,
                }
        })
    });
    explicit & common & values
}

fn admits_null(schema: &Value) -> bool {
    if schema.get("if").is_some() || schema.get("then").is_some() {
        return true;
    }
    schema.get("$ref").is_none()
        && schema.get("type").is_none_or(|t| t == "null")
        && schema["enum"]
            .as_array()
            .is_none_or(|v| v.contains(&Value::Null))
        && schema["allOf"]
            .as_array()
            .is_none_or(|v| v.iter().all(admits_null))
        && ["oneOf", "anyOf"].iter().all(|key| {
            schema[key]
                .as_array()
                .is_none_or(|v| v.iter().any(admits_null))
        })
}

// The same layers govern both the field names in an SDK type and the encoder
// sites. Keep alternatives separate instead of expanding products of unions.
pub(super) type Branch<'a> = (&'a Value, Constraints<'a>);

#[derive(Clone, Copy)]
pub(super) enum Position<'a> {
    Item,
    Property(&'a str),
    Extra,
}

pub(super) struct Constraints<'a> {
    layers: Vec<&'a Value>,
    alternatives: Vec<(&'static str, Rc<[Branch<'a>]>)>,
    nullable: bool,
}

impl<'a> Constraints<'a> {
    pub(super) fn new(schemas: &[&'a Value]) -> Self {
        let mut layers = Vec::new();
        for schema in schemas {
            conjuncts(schema, &mut layers);
        }
        let mut alternatives = Vec::new();
        let mut index = 0;
        while index < layers.len() {
            let layer = layers[index];
            index += 1;
            for keyword in ["anyOf", "oneOf"] {
                let Some(branches) = layer[keyword].as_array() else {
                    continue;
                };
                let active: Vec<_> = branches
                    .iter()
                    .filter(|b| b["type"] != "null" && b["enum"] != json!([null]))
                    .collect();
                match active.as_slice() {
                    [] => {}
                    [only] => conjuncts(only, &mut layers),
                    _ => alternatives.push((
                        keyword,
                        active.into_iter().map(|s| (s, Self::new(&[s]))).collect(),
                    )),
                }
            }
        }
        Self {
            layers,
            alternatives,
            nullable: schemas.iter().all(|s| admits_null(s)),
        }
    }

    pub(super) fn kinds(&self) -> Kinds {
        let mut kinds = self
            .layers
            .iter()
            .fold(ALL, |mask, s| mask & layer_kinds(s));
        for (_, branches) in &self.alternatives {
            kinds &= branches.iter().fold(0, |mask, (_, b)| mask | b.kinds());
        }
        kinds
    }

    pub(super) fn binding(&self, kinds: Kinds) -> bool {
        self.expression(kinds) == Some(Expression::Binding)
    }

    fn expression(&self, inherited: Kinds) -> Option<Expression> {
        let kind = self.kinds() & inherited;
        self.layers
            .iter()
            .find_map(|s| match s["$ref"].as_str().and_then(common_name) {
                Some("DataBinding") => Some(Expression::Binding),
                Some("FunctionCall") => Some(Expression::Call),
                Some(
                    "DynamicString" | "DynamicNumber" | "DynamicBoolean" | "DynamicStringList",
                ) if kind == OBJECT => Some(Expression::BindingOrCall),
                Some("DynamicValue")
                    if kind == OBJECT
                        && self.layers.iter().any(|s| {
                            s["required"].as_array().is_some_and(|keys| {
                                keys.iter().any(|key| key == "@path" || key == "@call")
                            })
                        }) =>
                {
                    Some(Expression::BindingOrCall)
                }
                _ => None,
            })
            .or_else(|| {
                self.alternatives.iter().find_map(|(_, branches)| {
                    // An outer constraint can exclude literal alternatives.
                    // Every remaining branch must be an expression, but the
                    // binding and call branches use distinct SDK keys.
                    let mut roles = branches
                        .iter()
                        .filter(|(_, branch)| branch.kinds() & kind != 0)
                        .map(|(_, branch)| branch.expression(kind));
                    let first = roles.next()??;
                    roles.try_fold(first, |role, next| {
                        Some(if role == next? {
                            role
                        } else {
                            Expression::BindingOrCall
                        })
                    })
                })
            })
    }

    fn child(&self, position: Position<'_>) -> Self {
        let mut child = Self::new(&child_constraints(&self.layers, position));
        if let Position::Property(name) = position {
            for layer in &self.layers {
                if let Some(common) = layer["$ref"].as_str().and_then(common_name)
                    && let Some(schema) = common_property(common, name)
                {
                    let member = Self::new(&[schema]);
                    child.layers.extend(member.layers);
                    child.alternatives.extend(member.alternatives);
                    child.nullable &= member.nullable;
                }
            }
        }
        // A constraint on a named field can be outside the union of the
        // objects defining it. Inspect the projected layers at this position,
        // not the original alternative from an enclosing object.
        for (keyword, choices) in &self.alternatives {
            let projected: Rc<[_]> = choices
                .iter()
                .filter(|(_, branch)| {
                    let container = if matches!(position, Position::Item) {
                        ARRAY
                    } else {
                        OBJECT
                    };
                    branch.kinds() & container != 0
                })
                .map(|(schema, branch)| (*schema, branch.child(position)))
                .collect();
            if !projected.is_empty() {
                child.nullable &= projected.iter().any(|(_, b)| b.nullable);
                child.alternatives.push((keyword, projected));
            }
        }
        child
    }

    pub(super) fn conversions(
        &self,
        path: &str,
        mut layers: Vec<&'a Value>,
        inherited: Kinds,
    ) -> Result<Vec<&'a Value>> {
        // Chosen wire sites can combine several shapes. Only the original
        // conjunction constrains other unions at the same position.
        let kind = self.kinds() & inherited;
        layers.extend_from_slice(&self.layers);
        let mut unions: Vec<_> = self.alternatives.iter().collect();
        // Another union at the same position can disambiguate a role.
        while !unions.is_empty() {
            let mut deferred = Vec::new();
            let mut failure = None;
            let mut changed = false;
            for group @ (keyword, alternatives) in unions {
                match select_conversions(alternatives, keyword, path, &layers, kind) {
                    Ok(Some(candidate)) => {
                        layers = candidate;
                        changed = true;
                    }
                    Ok(None) => {}
                    Err(error) => {
                        failure.get_or_insert(error);
                        deferred.push(group);
                    }
                }
            }
            if !changed && let Some(error) = failure {
                return Err(error);
            }
            unions = deferred;
        }
        Ok(layers)
    }
}

// Project common object members just as if their schemas were inline.
fn common_property(common: &str, name: &str) -> Option<&'static Value> {
    use std::sync::LazyLock;
    static MEMBERS: LazyLock<Value> = LazyLock::new(|| {
        json!({
            "Action":{"functionCall": common_ref("FunctionCall"),
                "event":{"properties":{"userMessage":common_ref("DynamicString")}}},
            "CheckRule":{"condition":{"type":"object","anyOf":[common_ref("DataBinding"),common_ref("FunctionCall")]}},
            "AccessibilityAttributes":{"label":common_ref("DynamicString"),
                "description":common_ref("DynamicString"),"hidden":common_ref("DynamicBoolean")}
        })
    });
    MEMBERS.get(common)?.get(name)
}

pub(super) fn child_constraints<'a>(
    layers: &[&'a Value],
    position: Position<'_>,
) -> Vec<&'a Value> {
    layers
        .iter()
        .filter_map(|s| match position {
            Position::Property(name) => s["properties"]
                .get(name)
                .or_else(|| s.get("additionalProperties").filter(|v| v.is_object())),
            Position::Item => s.get("items"),
            Position::Extra => s.get("additionalProperties").filter(|v| v.is_object()),
        })
        .collect()
}

pub(super) struct Field {
    pub(super) name: String,
    pub(super) required: bool,
    // A required key with no named schema uses the dictionary default.
    pub(super) kind: Option<Type>,
}

pub(super) enum Type {
    Named([&'static str; 3]),
    Enum(Vec<Value>),
    Intersection(Vec<Type>),
    Union(Vec<Type>),
    Array(Box<Type>),
    Object(Vec<Field>, Option<Box<Type>>),
}

impl Type {
    const UNKNOWN: Self = Self::Named(["unknown", "Any", "Value"]);

    pub(super) fn analyze(schema: &Value, scope: &Constraints<'_>) -> Result<Self> {
        let normalized = normalize_conjunction(schema.clone(), None);
        Self::parse(&normalized, scope)
    }

    fn parse(schema: &Value, scope: &Constraints<'_>) -> Result<Self> {
        if !schema.is_object() {
            bail!("unsupported schema fragment: {schema}");
        }
        if schema.as_object().is_some_and(Map::is_empty) {
            return Ok(Self::UNKNOWN);
        }
        if let Some(reference) = schema["$ref"].as_str() {
            return Ok(Self::Named(
                common_name(reference)
                    .and_then(common_type)
                    .with_context(|| format!("unsupported schema reference: {reference}"))?,
            ));
        }
        if let Some(layers) = schema["allOf"].as_array() {
            return Ok(Self::Intersection(
                layers
                    .iter()
                    .filter(|s| s.get("if").is_none() && s.get("then").is_none())
                    .map(|s| Self::parse(s, scope))
                    .collect::<Result<_>>()?,
            ));
        }
        if let Some(union) = schema
            .get("anyOf")
            .or_else(|| schema.get("oneOf"))
            .and_then(Value::as_array)
        {
            let kinds = scope.kinds();
            let choices = union
                .iter()
                .map(|s| (s, Constraints::new(&[s])))
                .filter(|(_, branch)| {
                    branch.kinds() & kinds != 0 || (scope.nullable && branch.nullable)
                })
                .map(|(s, mut branch)| {
                    if s["type"] == "null" {
                        return Ok(Self::Enum(vec![Value::Null]));
                    }
                    branch.layers.extend_from_slice(&scope.layers);
                    // Preserve constraints shared by the other union groups
                    // without materializing combinations of alternatives.
                    branch
                        .alternatives
                        .extend(scope.alternatives.iter().cloned());
                    branch.nullable &= scope.nullable;
                    Self::parse(s, &branch)
                })
                .collect::<Result<Vec<_>>>()?;
            if choices.is_empty() {
                bail!("no applicable union branches");
            }
            return Ok(Self::Union(choices));
        }
        if let Some(values) = schema["enum"].as_array() {
            return Ok(Self::Enum(values.clone()));
        }
        // Object keywords constrain only the object alternatives. A literal
        // sibling of a binding is still a valid input to the same union.
        let explicit = schema["type"].as_str();
        let object_keywords = ["properties", "required", "additionalProperties"]
            .iter()
            .any(|k| schema.get(*k).is_some());
        let expression = scope.expression(if object_keywords { OBJECT } else { ALL });
        let kind = explicit
            .or_else(|| expression.map(|_| "object"))
            .or_else(|| scope.layers.iter().find_map(|s| known_type(s)));
        match kind {
            Some("string") => Ok(Self::Named(["string", "str", "String"])),
            Some("number" | "integer") => Ok(Self::Named(["number", "float", "f64"])),
            Some("boolean") => Ok(Self::Named(["boolean", "bool", "bool"])),
            Some("array") => {
                let item = match schema.get("items") {
                    Some(items) => Self::analyze(items, &scope.child(Position::Item))?,
                    None => Self::UNKNOWN,
                };
                Ok(Self::Array(Box::new(item)))
            }
            Some("object") => {
                let keys = expression.map_or(&[][..], Expression::keys);
                let sdk_key = |name: &str| {
                    keys.iter()
                        .find(|(wire, _)| *wire == name)
                        .map_or_else(|| name.to_owned(), |(_, sdk)| (*sdk).to_owned())
                };
                let mut required: BTreeSet<_> = schema["required"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .collect();
                let mut fields = Vec::new();
                for (name, value) in schema["properties"].as_object().into_iter().flatten() {
                    let kind = Self::analyze(value, &scope.child(Position::Property(name)))?;
                    let sdk = sdk_key(name);
                    if sdk != *name
                        && (schema["properties"].get(&sdk).is_some()
                            || schema["required"]
                                .as_array()
                                .is_some_and(|keys| keys.iter().any(|key| key == &sdk)))
                    {
                        bail!("ambiguous SDK key {sdk}");
                    }
                    fields.push(Field {
                        required: required.remove(name.as_str()),
                        name: sdk,
                        kind: Some(kind),
                    });
                }
                for name in required {
                    fields.push(Field {
                        name: sdk_key(name),
                        required: true,
                        kind: None,
                    });
                }
                let extra = schema
                    .get("additionalProperties")
                    .filter(|v| v.is_object())
                    .map(|v| Self::analyze(v, &scope.child(Position::Extra)).map(Box::new))
                    .transpose()?;
                let record = Self::Object(fields, extra);
                if explicit.is_some() || expression.is_none() {
                    return Ok(record);
                }
                let mut choices = vec![record];
                for (shape, literal) in [
                    (STRING, Self::Named(["string", "str", "String"])),
                    (NUMBER, Self::Named(["number", "float", "f64"])),
                    (BOOLEAN, Self::Named(["boolean", "bool", "bool"])),
                    (ARRAY, Self::Array(Box::new(Self::UNKNOWN))),
                ] {
                    if scope.kinds() & shape != 0 {
                        choices.push(literal);
                    }
                }
                if scope.nullable {
                    choices.push(Self::Enum(vec![Value::Null]));
                }
                Ok(Self::Union(choices))
            }
            _ => bail!("unsupported schema fragment: {schema}"),
        }
    }
}

impl Property {
    pub(super) fn analyze(
        name: String,
        schema: Value,
        required: bool,
        literal: bool,
    ) -> Result<Self> {
        validate_enums(&schema)?;
        let scope = Constraints::new(&[&schema]);
        let path = site_segment(&name);
        let mut sites = Sites::new();
        if literal {
            sites.insert(path.clone(), "literal");
        }
        layer_sites(
            &scope.conversions(&path, Vec::new(), ALL)?,
            &path,
            &mut sites,
        )?;
        // Encoders consume a whole value at a conversion site. Descendant
        // roles requiring a different conversion would silently be skipped.
        for (site, role) in &sites {
            if *role == "literal" {
                continue;
            }
            for (at, _) in site.match_indices('.') {
                if let Some(&parent) = sites.get(&site[..at])
                    && parent != "literal"
                    && !(matches!(parent, "expression" | "fields") && *role == "expression")
                {
                    bail!(
                        "{site}: {role} conversion is shadowed by {parent} at {}",
                        &site[..at]
                    );
                }
            }
        }
        let kind = Type::analyze(&schema, &scope)?;
        let string_enum = schema["enum"]
            .as_array()
            .filter(|values| values.iter().all(Value::is_string))
            .cloned();
        Ok(Self {
            name,
            required,
            kind,
            sites,
            string_enum,
        })
    }
}
