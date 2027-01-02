//! Resolve the constraints on one SDK value before choosing an output language.
use super::*;
use std::rc::Rc;

// JSON Schema uses ECMAScript regex semantics. Only an anchored literal
// can prove disjointness here. In particular Unicode word classes differ.
fn literal_call_prefix(pattern: &str) -> Option<&str> {
    let prefix = pattern.strip_prefix('^')?;
    let prefix = prefix.strip_suffix('$').unwrap_or(prefix);
    prefix
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
        .then_some(prefix)
}

// Site keys are already escaped by site_segment. Keep the escaped names
// throughout so a literal dot in a function name cannot split a selector.
struct CallArguments<'a> {
    open: bool,
    prefixes: Vec<&'a str>,
    common: Sites,
    selected: BTreeMap<String, Sites>,
}

impl<'a> CallArguments<'a> {
    fn collect(
        path: &str,
        sites: &Sites,
        names: Option<BTreeSet<&str>>,
        prefixes: Vec<&'a str>,
    ) -> Self {
        let mut args = Self {
            open: names.is_none(),
            prefixes,
            common: Sites::new(),
            selected: names
                .into_iter()
                .flatten()
                .map(|name| (site_segment(name), Sites::new()))
                .collect(),
        };
        // An open union may also contain exact selectors from nested
        // alternatives. Keep those distinct from the open remainder.
        for (site, role) in sites {
            if !is_expression_site(role) && *role != "check-condition" {
                continue;
            }
            let suffix = &site[path.len()..];
            let (rules, argument) =
                match suffix.strip_prefix(".~6.").and_then(|s| s.split_once('.')) {
                    Some((name, rest)) => (args.selected.entry(name.to_owned()).or_default(), rest),
                    None => (&mut args.common, suffix.trim_start_matches('.')),
                };
            if argument == "args" || argument.starts_with("args.") {
                rules.insert(argument.to_owned(), *role);
            }
        }
        args
    }

    fn validate(path: &str, branches: &[Self]) -> Result<()> {
        let reject = |site: &str| {
            anyhow::anyhow!(
                "{path}.{site}: cannot select argument conversion for an open function name"
            )
        };
        // Global validators reach even disjoint names. Compare open rules
        // with the other open remainders and with every exact selector.
        let open: Vec<_> = branches.iter().filter(|b| b.open).collect();
        if let Some((first, rest)) = open.split_first() {
            for other in rest {
                if first.common != other.common {
                    return Err(reject("args"));
                }
            }
        }
        let mut named = BTreeMap::new();
        for branch in branches {
            for (name, selected) in &branch.selected {
                let mut rules = branch.common.clone();
                rules.extend(selected.clone());
                for other in &open {
                    if other.selected.contains_key(name) {
                        continue;
                    }
                    for (site, role) in &other.common {
                        if rules.get(site) != Some(role) {
                            return Err(reject(site));
                        }
                    }
                    if other.prefixes.iter().all(|prefix| name.starts_with(prefix)) {
                        for (site, role) in &rules {
                            if other.common.get(site) != Some(role) {
                                return Err(reject(site));
                            }
                        }
                    }
                }
                if named.get(name).is_some_and(|previous| previous != &rules) {
                    return Err(reject(name));
                }
                named.insert(name, rules);
            }
        }
        Ok(())
    }
}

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

// Bit positions in the pair passed to required_masks.
const FIRST_KEY: u8 = 1;
const SECOND_KEY: u8 = 2;
const BOTH_KEYS: u8 = FIRST_KEY | SECOND_KEY;

// One description drives both the SDK key names and the encoder's traversal.
// Only fields and expression consume an entire object.
#[derive(Clone, Copy)]
pub(super) enum WireType {
    Child,
    Children,
    Text,
    Binding,
    Call,
    Dynamic(Kinds),
    DynamicValue,
    CheckCondition,
    Fields,
    Record(&'static [(&'static str, WireType)]),
}

impl WireType {
    pub(super) fn of(schema: &Value) -> Option<Self> {
        use WireType::*;
        let reference = schema["$ref"].as_str()?;
        Some(match common_name(reference)? {
            "ComponentId" | "Child" => Child,
            "ChildList" => Children,
            "DataBinding" => Binding,
            "FunctionCall" => Call,
            "DynamicString" => Dynamic(STRING),
            "DynamicNumber" => Dynamic(NUMBER),
            "DynamicBoolean" => Dynamic(BOOLEAN),
            "DynamicStringList" => Dynamic(ARRAY),
            "DynamicValue" => DynamicValue,
            "Action" => Record(&[
                ("functionCall", Call),
                (
                    "event",
                    Record(&[("userMessage", Dynamic(STRING)), ("context", Fields)]),
                ),
            ]),
            "CheckRule" if reference.starts_with(COMMON_1) => {
                Record(&[("condition", CheckCondition)])
            }
            "CheckRule" => Record(&[("condition", Dynamic(BOOLEAN))]),
            "AccessibilityAttributes" => Record(&[
                ("label", Dynamic(STRING)),
                ("description", Dynamic(STRING)),
                ("hidden", Dynamic(BOOLEAN)),
            ]),
            _ => return None,
        })
    }

    fn kinds(self) -> Kinds {
        match self {
            Self::Child | Self::Text => STRING,
            Self::Children => ARRAY | OBJECT,
            Self::Dynamic(literal) => literal | OBJECT,
            Self::DynamicValue => ALL,
            _ => OBJECT,
        }
    }

    fn child(self, position: Position<'_>) -> Option<Self> {
        use Position::*;
        match (self, position) {
            (Self::Children, Item | Property("componentId")) => Some(Self::Child),
            (Self::Children, Property("path")) => Some(Self::Text),
            (Self::Children, Extra(named)) if named.get("componentId").is_none() => {
                Some(Self::Child)
            }
            (Self::Record(members), Property(key)) => members
                .iter()
                .find_map(|(name, member)| (*name == key).then_some(*member)),
            (Self::Call, Property("@call")) => Some(Self::Text),
            (Self::Call | Self::Dynamic(_), Property("args")) => Some(Self::Fields),
            (Self::Fields, Property(_) | Extra(_)) | (Self::DynamicValue, _) => {
                Some(Self::DynamicValue)
            }
            _ => None,
        }
    }

    pub(super) fn sites(self, path: &str, out: &mut Sites) -> Result<()> {
        let role = match self {
            Self::Text => return Ok(()),
            Self::Child => "child",
            Self::Children => "children",
            Self::Fields => "fields",
            Self::Record(members) => {
                for (key, member) in members {
                    let field = format!("{path}.{key}");
                    if matches!(member, Self::Record(_)) {
                        add_site(out, field.clone(), "literal")?;
                    }
                    let role = match member {
                        Self::Binding => Some("binding"),
                        Self::Call => Some("call"),
                        Self::CheckCondition => {
                            add_site(out, format!("{field}.~5"), "check-condition")?;
                            Some("expression-object")
                        }
                        Self::Dynamic(_) => Some("expression-value"),
                        _ => None,
                    };
                    if let Some(role) = role {
                        add_site(out, field, role)?;
                    } else {
                        member.sites(&field, out)?;
                    }
                }
                return Ok(());
            }
            _ => "expression",
        };
        add_site(out, path.to_owned(), role)
    }
}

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
    let common = WireType::of(schema).map_or(ALL, WireType::kinds);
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

// Each applicable layer in a conjunction contributes required keys.
pub(super) fn requires(layers: &[&Value], name: &str) -> bool {
    layers.iter().any(|s| {
        layer_kinds(s) & OBJECT != 0
            && s["required"]
                .as_array()
                .is_some_and(|keys| keys.iter().any(|key| key == name))
    })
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
    Extra(&'a Value),
}

#[derive(Clone)]
pub(super) struct Constraints<'a> {
    pub(super) inherited: Option<WireType>,
    layers: Vec<&'a Value>,
    alternatives: Vec<(&'static str, Rc<[Branch<'a>]>)>,
    nullable: bool,
}

fn intersect_names<'a>(sets: impl Iterator<Item = BTreeSet<&'a str>>) -> Option<BTreeSet<&'a str>> {
    sets.reduce(|mut names, other| {
        names.retain(|name| other.contains(name));
        names
    })
}

fn collect_names<'a>(
    sets: impl Iterator<Item = Option<BTreeSet<&'a str>>>,
) -> Option<BTreeSet<&'a str>> {
    let mut names = BTreeSet::new();
    for set in sets {
        names.extend(set?);
    }
    Some(names)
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
            inherited: None,
            layers,
            alternatives,
            nullable: schemas.iter().all(|s| admits_null(s)),
        }
    }

    fn wire_types(&self) -> impl Iterator<Item = WireType> {
        self.layers
            .iter()
            .filter_map(|s| WireType::of(s))
            .chain(self.inherited)
    }

    // Only the presence of two keys matters. A conjunction of many unions
    // still has at most four possible masks, independent of branch order.
    fn required_masks(&self, keys: [&str; 2], present: Option<&str>) -> BTreeSet<u8> {
        if self.kinds() & OBJECT == 0
            || present.is_some_and(|name| {
                self.layers.iter().any(|s| {
                    s["additionalProperties"] == false
                        && s["properties"].get(name).is_none()
                        && s.get("patternProperties").is_none()
                }) || self.wire_types().any(|w| match w {
                    WireType::Binding => name != "@path",
                    WireType::Call => name == "@path",
                    _ => false,
                })
            })
        {
            return BTreeSet::new();
        }
        let required = |key: &str| {
            requires(&self.layers, key)
                || self.wire_types().any(|w| {
                    matches!(
                        (w, key),
                        (WireType::Call, "@call" | "args")
                            | (WireType::Binding, "@path")
                            | (WireType::Children, "componentId" | "path")
                    )
                })
        };
        let mut mask = 0;
        if required(keys[0]) {
            mask |= FIRST_KEY;
        }
        if required(keys[1]) {
            mask |= SECOND_KEY;
        }
        self.combine_masks(mask, |branch| branch.required_masks(keys, present))
    }

    // Keep the child-list origin through nested narrowing. A stray items
    // keyword on an object cannot establish a template.
    fn has_child_array(&self, inherited_items: bool) -> bool {
        let child_items = inherited_items
            || self
                .child(Position::Item)
                .has_role(STRING, |w| matches!(w, WireType::Child));
        (self.kinds() & ARRAY != 0 && child_items)
            || self
                .alternatives
                .iter()
                .any(|(_, branches)| branches.iter().any(|(_, b)| b.has_child_array(child_items)))
    }

    pub(super) fn conjunctive_layers(&mut self) {
        self.alternatives.clear();
    }

    pub(super) fn sites(&self, path: &str, out: &mut Sites) -> Result<()> {
        self.sites_for(path, out, ALL)
    }

    fn sites_for(&self, path: &str, out: &mut Sites, inherited: Kinds) -> Result<()> {
        let kinds = self.kinds() & inherited;
        let expression = self.expression_site(kinds);
        let selected_calls = if self.alternatives.is_empty() {
            None
        } else {
            self.branch_call_names(kinds, false)
                .filter(|names| !names.is_empty())
        };
        let layers = self.conversions(path, Vec::new(), kinds)?;
        if let Some(role @ ("call" | "nullable-call" | "call-value")) = expression
            && let Some(names) = selected_calls
        {
            add_site(out, path.to_owned(), role)?;
            return self.selected_call_sites(path, out, kinds, names);
        }
        let named = selected_calls.is_some() || self.has_named_calls(kinds);
        if named {
            // The root conversion and any conjunctive sites are shared.
            // Chosen conversion layers must not publish one call's arguments
            // as constraints on all other calls.
            layer_sites(&self.layers, path, out, kinds, self.inherited, true)?;
            add_site(out, path.to_owned(), "expression")?;
        } else {
            layer_sites(&layers, path, out, kinds, self.inherited, false)?;
        }
        if out.get(path).is_some_and(|role| is_expression_site(role))
            && let Some(role) = expression
        {
            out.insert(path.to_owned(), role);
        }
        let argument_site = |suffix: &str| suffix == ".args" || suffix.starts_with(".args.");
        // Structurally equivalent alternatives may use different validators
        // for the same child. Keep the union of those admissible forms.
        for (_, branches) in &self.alternatives {
            let mut merged = Sites::new();
            let named = if selected_calls.is_none() {
                Self::named_call_branches(branches, kinds, self.direct_call())
            } else {
                None
            };
            let mut call_rules = Vec::new();
            for (index, (schema, branch)) in branches
                .iter()
                .filter(|(_, branch)| branch.kinds() & kinds != 0)
                .enumerate()
            {
                let inherited_branch = if self.direct_call()
                    && !branch.direct_call()
                    && branch
                        .branch_call_names(kinds, true)
                        .is_some_and(|names| !names.is_empty())
                {
                    let mut scoped = branch.clone();
                    scoped.inherited = Some(WireType::Call);
                    scoped.nullable = false;
                    Some(scoped)
                } else {
                    None
                };
                let branch = inherited_branch.as_ref().unwrap_or(branch);
                let mut sites = Sites::new();
                branch.sites_for(path, &mut sites, kinds)?;
                let names = named.as_ref().map(|names| &names[index]);
                if names.is_some_and(|names| !names.is_empty())
                    && let Some(expression) = branch.expression_site(kinds)
                {
                    // The outer common FunctionCall can provide the root
                    // conversion while the branch only adds argument sites.
                    sites.entry(path.to_owned()).or_insert(expression);
                    validate_conversion_sites(&mut sites)?;
                }
                // Exact names are the only runtime argument selectors. An
                // open call can publish just rules common to its alternatives.
                if selected_calls.is_none()
                    && (self.direct_call()
                        || branch.direct_call()
                        || branch.expression(kinds) == Some(Expression::Call))
                {
                    let calls = branch.branch_call_names(kinds, self.direct_call());
                    if calls.as_ref().is_none_or(|names| !names.is_empty()) {
                        let constraints = Self::new(&child_constraints(
                            &branch.layers,
                            Position::Property("@call"),
                        ));
                        let patterns = constraints
                            .layers
                            .iter()
                            .filter_map(|layer| layer["pattern"].as_str())
                            .filter_map(literal_call_prefix)
                            .collect::<Vec<_>>();
                        call_rules.push(CallArguments::collect(path, &sites, calls, patterns));
                    }
                }
                let record = out.get(path) == Some(&"expression")
                    && super::expression_fields(
                        schema,
                        &super::conversion_sites_for(
                            &branch.conversions(path, Vec::new(), kinds)?,
                            path,
                            branch.has_named_calls(kinds),
                        )?,
                        path,
                    );
                for (site, role) in sites {
                    let suffix = &site[path.len()..];
                    let argument = argument_site(suffix);
                    let scoped = names.is_some_and(|names| !names.is_empty()) && argument;
                    if site == path
                        || selected_calls.is_some()
                            && (suffix.starts_with(".~6.") || argument && !record)
                        || !(is_expression_site(role)
                            || role == "check-condition"
                            || role == "literal" && (scoped || suffix.starts_with(".~6.")))
                    {
                        continue;
                    }
                    if let Some(names) = names.filter(|_| scoped) {
                        for name in names {
                            let selector = site_segment(name);
                            let site = format!("{path}.~6.{selector}{suffix}");
                            merged.insert(site, role);
                        }
                        continue;
                    }
                    // These constraints belong only to the literal record.
                    // A function's own argument constraints use the ordinary paths.
                    let site = if record {
                        format!("{path}.~4{}", &site[path.len()..])
                    } else {
                        site
                    };
                    merged
                        .entry(site)
                        .and_modify(|old| *old = union_site(old, role))
                        .or_insert(role);
                }
            }
            CallArguments::validate(path, &call_rules)?;
            for (site, role) in merged {
                if let Some(existing) = out.get_mut(&site) {
                    if is_expression_site(existing) {
                        *existing = union_site(existing, role);
                    }
                } else if out.get(path).is_some_and(|role| is_expression_site(role)) {
                    // The enclosing expression encodes its descendants.
                    // Keep the validators of the branch that owns them.
                    out.insert(site, role);
                }
            }
        }
        // Literal and binding alternatives may share this field with calls.
        // Keep their conversions, but project the selected call through every
        // layer so combining sibling conversions cannot widen its arguments.
        if let Some(names) = selected_calls {
            self.selected_call_sites(path, out, kinds, names)?;
        }
        if !self.alternatives.is_empty() {
            self.narrow_sites(path, out, kinds)?;
        }
        let item = format!("{path}.*");
        let component = format!("{path}.componentId");
        if out.get(&component) != Some(&"child")
            || kinds & OBJECT == 0
            || !self.has_child_array(false)
        {
            return Ok(());
        }
        // Check the original alternatives, including guards in other allOf
        // layers, before treating an inline child reference as a template.
        let masks = self.required_masks(["componentId", "path"], None);
        if !masks.contains(&BOTH_KEYS) {
            return Ok(());
        }
        let binding = self.child(Position::Property("path"));
        if masks.len() != 1 || binding.nullable || binding.kinds() != STRING {
            bail!("{path}: ambiguous template path");
        }
        if kinds & ARRAY != 0 && out.get(&item) != Some(&"child") {
            bail!("{path}: ambiguous child array conversion");
        }
        add_site(out, path.to_owned(), "children")?;
        out.remove(&item);
        out.remove(&component);
        Ok(())
    }

    fn selected_call_sites(
        &self,
        path: &str,
        out: &mut Sites,
        kinds: Kinds,
        names: BTreeSet<&'a str>,
    ) -> Result<()> {
        for name in names {
            let Some(scope) = self.select_call(name, kinds) else {
                continue;
            };
            for layer in &scope.layers {
                validate_wire_positions(layer, path)?;
            }
            let selector = format!("{path}.~6.{}", site_segment(name));
            let mut sites = Sites::from([(selector.clone(), "call")]);
            scope
                .child(Position::Property("args"))
                .sites(&format!("{selector}.args"), &mut sites)?;
            validate_conversion_sites(&mut sites)?;
            sites.remove(&selector);
            out.extend(sites);
        }
        Ok(())
    }

    // Select one name in every union before projecting its arguments. Distinct
    // groups remain conjunctive, while any surviving siblings remain a union.
    fn select_call(&self, name: &str, kinds: Kinds) -> Option<Self> {
        if self
            .branch_call_names(kinds, true)
            .is_some_and(|names| !names.contains(name))
        {
            return None;
        }
        let mut selected = Self {
            inherited: Some(WireType::Call),
            layers: self.layers.clone(),
            alternatives: Vec::new(),
            nullable: false,
        };
        for (keyword, alternatives) in &self.alternatives {
            let branches: Vec<_> = alternatives
                .iter()
                .filter_map(|(schema, branch)| {
                    branch
                        .select_call(name, kinds)
                        .map(|branch| (*schema, branch))
                })
                .collect();
            match branches.len() {
                0 => return None,
                1 => {
                    let (_, branch) = branches.into_iter().next().unwrap();
                    selected.layers.extend(branch.layers);
                    selected.alternatives.extend(branch.alternatives);
                }
                _ => selected.alternatives.push((keyword, branches.into())),
            }
        }
        Some(selected)
    }

    fn property_names<'b>(&'b self, names: &mut BTreeSet<&'b str>) {
        for layer in &self.layers {
            if let Some(fields) = layer["properties"].as_object() {
                names.extend(fields.keys().map(String::as_str));
            }
        }
        for (_, alternatives) in &self.alternatives {
            for (_, branch) in alternatives.iter() {
                branch.property_names(names);
            }
        }
    }

    // Joining alternatives retains their conversions. Revisit each nested
    // site with all its projected constraints to keep conjunctive narrowing.
    fn narrow_sites(&self, path: &str, out: &mut Sites, kinds: Kinds) -> Result<()> {
        if let Some(role) = out.get_mut(path)
            && is_expression_site(role)
            && let Some(narrowed) = self.expression_site(kinds)
        {
            *role = narrowed;
        }
        let prefix = format!("{path}.");
        let has_site = |sites: &Sites, path: &str| {
            let descendants = format!("{path}.");
            sites.contains_key(path)
                || sites
                    .range(descendants.clone()..)
                    .next()
                    .is_some_and(|(name, _)| name.starts_with(&descendants))
        };
        if !out
            .range(prefix.clone()..)
            .next()
            .is_some_and(|(name, _)| name.starts_with(&prefix))
        {
            return Ok(());
        }
        // The outer shape already selects which set of child roles applies.
        // Projecting same-named fields across both branches would mix them.
        if has_site(out, &format!("{prefix}~4")) || has_site(out, &format!("{prefix}~6")) {
            return Ok(());
        }
        let mut names = BTreeSet::new();
        self.property_names(&mut names);
        for name in names {
            let field = format!("{prefix}{}", site_segment(&self.sdk_property(name)?));
            if has_site(out, &field) {
                self.child(Position::Property(name))
                    .narrow_sites(&field, out, ALL)?;
            }
        }
        for (suffix, position) in [("*", Position::Item), ("~3", Position::Extra(&Value::Null))] {
            let field = format!("{prefix}{suffix}");
            if has_site(out, &field) {
                self.child(position).narrow_sites(&field, out, ALL)?;
            }
        }
        Ok(())
    }

    fn expression_site(&self, kinds: Kinds) -> Option<&'static str> {
        let shape = match self.expression(kinds & OBJECT)? {
            Expression::Binding => 1,
            Expression::Call => 2,
            Expression::BindingOrCall => 3,
        };
        Some(expression_site(
            shape,
            self.kinds() & kinds & !OBJECT != 0,
            self.nullable,
        ))
    }

    pub(super) fn kinds(&self) -> Kinds {
        let mut kinds = self
            .layers
            .iter()
            .fold(self.inherited.map_or(ALL, WireType::kinds), |mask, s| {
                mask & layer_kinds(s)
            });
        for (_, branches) in &self.alternatives {
            kinds &= branches.iter().fold(0, |mask, (_, b)| mask | b.kinds());
        }
        kinds
    }

    // Test a possible object against every conjunction, keeping each union's
    // requirements together. Projecting each key separately would allow a
    // path from one alternative and a missing title from another.
    fn generated_shapes(&self, fields: &[(&str, Option<Kinds>)]) -> BTreeSet<u8> {
        if self.kinds() & OBJECT == 0
            || !self.layers.iter().all(|layer| {
                layer["required"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .all(|key| fields.iter().any(|(name, _)| key == name))
                    && fields.iter().all(|(name, kind)| {
                        let schema = layer["properties"]
                            .get(*name)
                            .or_else(|| layer.get("additionalProperties"));
                        schema.is_none_or(|s| {
                            s != false
                                && kind.is_none_or(|k| Constraints::new(&[s]).kinds() & k != 0)
                        })
                    })
            })
        {
            return BTreeSet::new();
        }
        // Track only the generated subset of the encoder's four possible keys.
        // Conjunctions combine subsets, alternatives keep them separate.
        let mut mask = 0;
        for (i, (name, _)) in fields.iter().enumerate() {
            if self.layers.iter().any(|s| {
                s["properties"].get(*name).is_some()
                    || s["required"]
                        .as_array()
                        .is_some_and(|keys| keys.iter().any(|k| k == name))
                    || s["additionalProperties"].is_object()
            }) {
                mask |= 1 << i;
            }
        }
        self.combine_masks(mask, |branch| branch.generated_shapes(fields))
    }

    fn combine_masks(&self, mask: u8, project: impl Fn(&Self) -> BTreeSet<u8>) -> BTreeSet<u8> {
        let mut masks = BTreeSet::from([mask]);
        for (_, branches) in &self.alternatives {
            let options: BTreeSet<_> = branches.iter().flat_map(|(_, b)| project(b)).collect();
            masks = masks
                .iter()
                .flat_map(|a| options.iter().map(move |b| a | b))
                .collect();
            if masks.is_empty() {
                break;
            }
        }
        masks
    }

    fn admits_shape(&self, fields: &[(&str, Option<Kinds>)]) -> bool {
        self.generated_shapes(fields)
            .contains(&((1 << fields.len()) - 1))
    }

    // A role inherited through a projected union still applies to the
    // adjacent constraints on that field, even if another branch omits it.
    fn has_role(&self, kinds: Kinds, matches: fn(WireType) -> bool) -> bool {
        self.wire_types().any(matches)
            || self.alternatives.iter().any(|(_, branches)| {
                branches.iter().any(|(_, branch)| {
                    branch.kinds() & kinds != 0 && branch.has_role(kinds, matches)
                })
            })
    }

    fn literal_expression(&self) -> Result<bool> {
        if !self.has_role(OBJECT, |w| matches!(w, WireType::DynamicValue)) {
            return Ok(false);
        }
        if self.admits_shape(&[("path", Some(STRING))]) {
            bail!("ambiguous SDK key path: a single string path becomes a binding");
        }
        let mut fields = vec![("call", Some(STRING)), ("args", Some(OBJECT))];
        for bits in 0..4 {
            fields.truncate(2);
            for (i, name) in ["returnType", "catalogId"].iter().enumerate() {
                if bits & (1 << i) != 0 {
                    // The encoder checks only the presence of these keys.
                    fields.push((name, None));
                }
            }
            if self.admits_shape(&fields) {
                bail!("ambiguous SDK key call: call and args become a function");
            }
        }
        Ok(true)
    }

    pub(super) fn expression_shape(&self, kinds: Kinds) -> bool {
        self.expression(kinds).is_some()
    }

    pub(super) fn admits_binding(&self, kinds: Kinds) -> bool {
        matches!(
            self.expression(kinds),
            Some(Expression::Binding | Expression::BindingOrCall)
        )
    }

    pub(super) fn has_named_calls(&self, kinds: Kinds) -> bool {
        self.alternatives.iter().any(|(_, branches)| {
            Self::named_call_branches(branches, kinds, self.direct_call()).is_some()
                || branches
                    .iter()
                    .any(|(_, branch)| branch.has_named_calls(kinds))
        })
    }

    fn direct_call(&self) -> bool {
        self.wire_types().any(|wire| matches!(wire, WireType::Call))
    }

    // Finite name constraints are properties of the whole conjunction, even
    // when an enum is itself combined with other schema layers.
    fn string_values(&self) -> Option<BTreeSet<&'a str>> {
        if self.kinds() & STRING == 0 {
            return Some(BTreeSet::new());
        }
        let direct = self.layers.iter().flat_map(|layer| {
            [
                layer
                    .get("const")
                    .map(|value| value.as_str().into_iter().collect()),
                layer["enum"]
                    .as_array()
                    .map(|values| values.iter().filter_map(Value::as_str).collect()),
            ]
            .into_iter()
            .flatten()
        });
        let alternatives = self.alternatives.iter().filter_map(|(_, branches)| {
            collect_names(branches.iter().map(|(_, branch)| branch.string_values()))
        });
        intersect_names(direct.chain(alternatives))
    }

    fn branch_call_names(&self, kinds: Kinds, inherited_call: bool) -> Option<BTreeSet<&'a str>> {
        if self.kinds() & kinds & OBJECT == 0
            || self
                .required_masks(["@path", "@call"], Some("@call"))
                .is_empty()
        {
            return Some(BTreeSet::new());
        }
        let call = inherited_call || self.expression(kinds) == Some(Expression::Call);
        let direct = call
            .then(|| {
                Self::new(&child_constraints(
                    &self.layers,
                    Position::Property("@call"),
                ))
                .string_values()
            })
            .flatten();
        let alternatives = self.alternatives.iter().filter_map(|(_, branches)| {
            collect_names(
                branches
                    .iter()
                    .map(|(_, branch)| branch.branch_call_names(kinds, call)),
            )
        });
        intersect_names(direct.into_iter().chain(alternatives))
    }

    pub(super) fn named_call_branches(
        alternatives: &[Branch<'a>],
        kinds: Kinds,
        inherited_call: bool,
    ) -> Option<Vec<BTreeSet<&'a str>>> {
        let mut used = BTreeSet::new();
        let mut call_branches = 0;
        let mut selectors = Vec::new();
        for (_, branch) in alternatives
            .iter()
            .filter(|(_, branch)| branch.kinds() & kinds != 0)
        {
            let names = branch.branch_call_names(kinds, inherited_call);
            if names.as_ref().is_none_or(|names| !names.is_empty()) {
                call_branches += 1;
            }
            // A catch-all or patterned call does not give its siblings a
            // common argument shape. Keep each finite branch's selector.
            let names = names.unwrap_or_default();
            if names.iter().any(|name| !used.insert(*name)) {
                return None;
            }
            selectors.push(names);
        }
        (!used.is_empty() && call_branches > 1).then_some(selectors)
    }

    pub(super) fn preserves_expression_literals(&self, inherited: Kinds) -> bool {
        let kinds = self.kinds() & inherited;
        kinds & OBJECT == 0
            && (kinds & ARRAY == 0
                || self
                    .child(Position::Item)
                    .preserves_expression_literals(ALL))
    }

    fn expression(&self, inherited: Kinds) -> Option<Expression> {
        let kind = self.kinds() & inherited;
        if kind == OBJECT
            && self.has_role(OBJECT, |w| {
                matches!(w, WireType::Dynamic(_) | WireType::DynamicValue)
            })
        {
            let masks = self.required_masks(["@path", "@call"], None);
            if !masks.is_empty() && !masks.contains(&0) {
                return Some(if masks.iter().all(|mask| mask & FIRST_KEY != 0) {
                    Expression::Binding
                } else if masks.iter().all(|mask| mask & SECOND_KEY != 0) {
                    Expression::Call
                } else {
                    Expression::BindingOrCall
                });
            }
        }
        // A union admits each of its roles. Intersect the roles of all
        // contributing layers, including those inherited through a field.
        let direct = self.wire_types().filter_map(|wire| match wire {
            WireType::Binding => Some(FIRST_KEY),
            WireType::Call => Some(SECOND_KEY),
            WireType::Dynamic(_) | WireType::CheckCondition if kind == OBJECT => Some(BOTH_KEYS),
            _ => None,
        });
        let groups = self.alternatives.iter().filter_map(|(_, branches)| {
            let mut roles = 0;
            for (_, branch) in branches.iter().filter(|(_, b)| b.kinds() & kind != 0) {
                roles |= match branch.expression(kind)? {
                    Expression::Binding => FIRST_KEY,
                    Expression::Call => SECOND_KEY,
                    Expression::BindingOrCall => BOTH_KEYS,
                };
            }
            (roles != 0).then_some(roles)
        });
        let roles = direct.chain(groups).reduce(|a, b| a & b)?;
        let masks = self.required_masks(["@path", "@call"], None);
        let required = if masks.is_empty() {
            0
        } else if masks.iter().all(|mask| mask & FIRST_KEY != 0) {
            FIRST_KEY
        } else if masks.iter().all(|mask| mask & SECOND_KEY != 0) {
            SECOND_KEY
        } else {
            BOTH_KEYS
        };
        match roles & required {
            FIRST_KEY => Some(Expression::Binding),
            SECOND_KEY => Some(Expression::Call),
            BOTH_KEYS => Some(Expression::BindingOrCall),
            _ => None, // No role survives the intersection.
        }
    }

    // A common property constrains only branches which can contain it.
    // Closed literal objects cannot turn a binding key into a literal key.
    fn expression_key(&self, key: &str) -> bool {
        let bit = match key {
            "@path" => FIRST_KEY,
            "@call" | "args" => SECOND_KEY,
            _ => return false,
        };
        self.has_role(OBJECT, |w| matches!(w, WireType::DynamicValue))
            && self
                .required_masks(["@path", "@call"], Some(key))
                .iter()
                .all(|m| m & bit != 0)
    }

    pub(super) fn sdk_property(&self, name: &str) -> Result<String> {
        let expression = self.expression(OBJECT);
        let literal = expression.is_none() && self.literal_expression()?;
        if literal
            && (name.starts_with("@@")
                || matches!(name, "@path" | "@call") && self.expression_key(name))
        {
            return Ok(name[1..].to_owned());
        }
        Ok(expression
            .map_or(&[][..], Expression::keys)
            .iter()
            .find(|(wire, _)| *wire == name)
            .map_or(name, |(_, sdk)| *sdk)
            .to_owned())
    }

    pub(super) fn child(&self, position: Position<'_>) -> Self {
        let mut child = Self::new(&child_constraints(&self.layers, position));
        // The call's args is a field map. A closed binding has no args.
        // Object discriminators never narrow the role of array elements.
        child.inherited = if matches!(position, Position::Property("args"))
            && (matches!(
                self.expression(OBJECT),
                Some(Expression::Call | Expression::BindingOrCall)
            ) || self.expression_key("args"))
        {
            Some(WireType::Fields)
        } else {
            self.wire_types().find_map(|wire| wire.child(position))
        };
        if !matches!(child.inherited, None | Some(WireType::DynamicValue)) {
            child.nullable = false;
        }
        // A constraint on a named field can be outside the union of the
        // objects defining it. Inspect the projected layers at this position,
        // not the original alternative from an enclosing object.
        let expression = self.expression(OBJECT);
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
                        && !(container == OBJECT
                            && expression.is_some()
                            && branch.layers.iter().any(|layer| {
                                layer["required"].as_array().is_some_and(|keys| {
                                    keys.iter().filter_map(Value::as_str).any(|key| {
                                        !matches!(key, "@path" | "@call" | "args" | "catalogId")
                                    })
                                })
                            }))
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
                match select_conversions(
                    alternatives,
                    keyword,
                    path,
                    &layers,
                    kind,
                    self.direct_call(),
                ) {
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
            Position::Extra(_) => s.get("additionalProperties").filter(|v| v.is_object()),
        })
        .collect()
}

#[derive(Clone)]
pub(super) struct Field {
    pub(super) name: String,
    pub(super) required: bool,
    // A required key with no named schema uses the dictionary default.
    pub(super) kind: Option<Type>,
}

#[derive(Clone)]
pub(super) enum Type {
    Named([&'static str; 3]),
    Enum(Vec<Value>),
    Intersection(Vec<Type>),
    Union(Vec<Type>),
    ExpressionChoice {
        expressions: Vec<Type>,
        literals: Vec<Type>,
    },
    Array(Box<Type>),
    Object(Vec<Field>, Option<Box<Type>>),
}

impl Type {
    const UNKNOWN: Self = Self::Named(["unknown", "Any", "Value"]);

    pub(super) fn analyze(schema: &Value, scope: &Constraints<'_>) -> Result<Self> {
        let inherited_string =
            (scope.kinds() == STRING && schema.get("pattern").is_some()).then_some("string");
        let normalized = normalize_conjunction(schema.clone(), inherited_string);
        let value = Self::parse(&normalized, scope)?;
        // Even a single surviving reference can admit both a binding and a
        // call. Keep ordinary JSON objects (e.g. DynamicValue) unrestricted.
        if !matches!(value, Self::ExpressionChoice { .. }) && scope.expression(OBJECT).is_some() {
            return Ok(Self::ExpressionChoice {
                expressions: vec![value],
                literals: vec![],
            });
        }
        Ok(value)
    }

    fn parse(schema: &Value, scope: &Constraints<'_>) -> Result<Self> {
        if !schema.is_object() {
            bail!("unsupported schema fragment: {schema}");
        }
        if schema.as_object().is_some_and(Map::is_empty) {
            return Ok(Self::UNKNOWN);
        }
        if let Some(reference) = schema["$ref"].as_str() {
            if reference.starts_with(COMMON_1) && common_name(reference) == Some("CheckRule") {
                return Ok(Self::Named(["V1CheckRule", "V1CheckRule", "Value"]));
            }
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
            let mut expressions = Vec::new();
            let mut literals = Vec::new();
            for (s, mut branch) in
                union
                    .iter()
                    .map(|s| (s, Constraints::new(&[s])))
                    .filter(|(_, branch)| {
                        branch.kinds() & kinds != 0 || (scope.nullable && branch.nullable)
                    })
            {
                if s["type"] == "null" {
                    literals.push(Self::Enum(vec![Value::Null]));
                    continue;
                }
                branch.inherited = scope.inherited;
                branch.layers.extend_from_slice(&scope.layers);
                // Preserve constraints shared by the other union groups
                // without materializing combinations of alternatives.
                branch
                    .alternatives
                    .extend(scope.alternatives.iter().cloned());
                branch.nullable &= scope.nullable;
                // Expression keys must be exclusive across the entire union,
                // even when each nested group also admits ordinary data.
                match Self::parse(s, &branch)? {
                    Self::ExpressionChoice {
                        expressions: nested,
                        literals: data,
                    } => {
                        expressions.extend(nested);
                        literals.extend(data);
                    }
                    ty if branch.expression(OBJECT).is_some() => expressions.push(ty),
                    ty => literals.push(ty),
                }
            }
            if !expressions.is_empty() {
                return Ok(Self::ExpressionChoice {
                    expressions,
                    literals,
                });
            }
            if literals.is_empty() {
                bail!("no applicable union branches");
            }
            return Ok(Self::Union(literals));
        }
        if let Some(values) = schema
            .get("const")
            .filter(|value| value.is_string())
            .map(std::slice::from_ref)
            .or_else(|| schema["enum"].as_array().map(Vec::as_slice))
        {
            // A nullable child may still have a separate enum: [null] branch.
            if values.iter().any(Value::is_string)
                && scope.has_role(STRING, |w| matches!(w, WireType::Child))
            {
                bail!("a child ID enum constrains wire IDs, not SDK keys");
            }
            return Ok(Self::Enum(values.to_vec()));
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
            .or_else(|| scope.layers.iter().find_map(|s| known_type(s)))
            .or_else(|| {
                (object_keywords
                    && (scope.kinds() == OBJECT
                        || scope.has_role(OBJECT, |w| {
                            matches!(w, WireType::DynamicValue | WireType::Fields)
                        })))
                .then_some("object")
            });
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
                let literal = expression.is_none() && scope.literal_expression()?;
                let sdk_key = |name: &str| {
                    if literal
                        && (name.starts_with("@@")
                            || matches!(name, "@path" | "@call") && scope.expression_key(name))
                    {
                        return name[1..].to_owned();
                    }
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
                // The SDK recognizes a call by the presence of both call and
                // an argument map, even when the wire schema omits args.
                let call = required.contains("@call")
                    && sdk_key("@call") == "call"
                    && !scope
                        .wire_types()
                        .any(|wire| matches!(wire, WireType::Call));
                if call {
                    required.insert("args");
                }
                // Check actual SDK names across the entire conjunction, including
                // aliases introduced by expression conversion and literal unescaping.
                let mut names = BTreeMap::new();
                for layer in &scope.layers {
                    let properties = layer["properties"]
                        .as_object()
                        .into_iter()
                        .flat_map(|p| p.keys().map(String::as_str));
                    let required_keys = layer["required"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str);
                    for wire in properties.chain(required_keys) {
                        let sdk = sdk_key(wire);
                        // Literal objects escape every SDK key starting with @.
                        // Only doubled wire prefixes have a literal preimage.
                        if literal && sdk.starts_with('@') && wire == sdk {
                            bail!("ambiguous SDK key {sdk}: literal key would be escaped");
                        }
                        if names
                            .insert(sdk.clone(), wire)
                            .is_some_and(|old| old != wire)
                        {
                            bail!("ambiguous SDK key {sdk}");
                        }
                    }
                }
                let mut fields = Vec::new();
                for (name, value) in schema["properties"].as_object().into_iter().flatten() {
                    let kind = Self::analyze(value, &scope.child(Position::Property(name)))?;
                    fields.push(Field {
                        required: required.remove(name.as_str()),
                        name: sdk_key(name),
                        kind: Some(kind),
                    });
                }
                for name in required {
                    fields.push(Field {
                        name: sdk_key(name),
                        required: true,
                        kind: match name {
                            "args" if call => Some(Self::Object(Vec::new(), None)),
                            "@path" | "@call" if sdk_key(name) != name => {
                                Some(Self::Named(["string", "str", "String"]))
                            }
                            _ => None,
                        },
                    });
                }
                let extra = schema
                    .get("additionalProperties")
                    .filter(|v| v.is_object())
                    .map(|v| {
                        Self::analyze(v, &scope.child(Position::Extra(&schema["properties"])))
                            .map(Box::new)
                    })
                    .transpose()?;
                // A dictionary layer constrains undeclared expression keys
                // even when another layer names those keys explicitly.
                {
                    let candidates: &[&str] = match expression {
                        Some(Expression::Binding) => &["@path"],
                        Some(Expression::Call) => &["@call", "args", "catalogId"],
                        Some(Expression::BindingOrCall) => &["@path", "@call", "args", "catalogId"],
                        None => &[],
                    };
                    for wire in candidates {
                        let name = sdk_key(wire);
                        let mut pattern_types = Vec::new();
                        for (pattern, constraint) in schema["patternProperties"]
                            .as_object()
                            .into_iter()
                            .flatten()
                        {
                            if regex::Regex::new(pattern)
                                .with_context(|| {
                                    format!("unsupported expression key pattern {pattern:?}")
                                })?
                                .is_match(wire)
                            {
                                pattern_types.push(Self::analyze(
                                    constraint,
                                    &scope.child(Position::Property(wire)),
                                )?);
                            }
                        }
                        let constraint = if pattern_types.is_empty() {
                            extra
                                .as_deref()
                                .filter(|_| schema["properties"].get(*wire).is_none())
                                .cloned()
                        } else {
                            Some(Type::Intersection(pattern_types))
                        };
                        if let Some(constraint) = constraint {
                            if let Some(field) = fields.iter_mut().find(|f| f.name == name) {
                                field.kind = Some(Type::Intersection(vec![
                                    field.kind.take().unwrap_or(Type::UNKNOWN),
                                    constraint,
                                ]));
                            } else {
                                fields.push(Field {
                                    name,
                                    required: false,
                                    kind: Some(constraint),
                                });
                            }
                        }
                    }
                }
                let record = Self::Object(fields, extra);
                if explicit.is_some() {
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

fn validate_conversion_sites(sites: &mut Sites) -> Result<()> {
    // Encoders consume a whole value at a conversion site. Descendant
    // roles requiring a different conversion would silently be skipped.
    let mut inherited = BTreeSet::new();
    for (site, role) in sites.iter() {
        if matches!(*role, "literal" | "check-condition") {
            continue;
        }
        for (at, _) in site.match_indices('.') {
            if let Some(&parent) = sites.get(&site[..at])
                && parent != "literal"
                && !((is_expression_site(parent) || parent == "fields") && is_expression_site(role))
            {
                if parent == "children" {
                    // The template owns componentId and array entries. Other
                    // object properties still follow their declared sites.
                    let suffix = &site[at + 1..];
                    if !matches!(suffix.split('.').next(), Some("*" | "componentId")) {
                        continue;
                    }
                    if *role == "child" && matches!(suffix, "*" | "componentId") {
                        inherited.insert(site.clone());
                        continue;
                    }
                }
                bail!(
                    "{site}: {role} conversion is shadowed by {parent} at {}",
                    &site[..at]
                );
            }
        }
    }
    sites.retain(|site, _| !inherited.contains(site));
    Ok(())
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
        scope.sites(&path, &mut sites)?;
        validate_conversion_sites(&mut sites)?;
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
