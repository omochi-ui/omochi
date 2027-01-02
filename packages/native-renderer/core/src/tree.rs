use super::{
    Item, Settings,
    drafts::{Drafts, Ownership, RecordChange, Template},
};
use crate::expressions::{Context, absolute, boolean, resolve_url};
use crate::text::dynamic_string;
use omochi_ui::A2uiSnapshot;
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

/// Validation feedback that does not prevent activation.
#[derive(Clone, Debug, Serialize)]
pub struct Notice {
    pub severity: String,
    pub message: String,
}

/// A mounted occurrence. Use its key for input and action callbacks, including inside templates.
#[derive(Clone, Debug, Serialize)]
pub struct Node {
    pub id: String,
    pub key: String,
    /// Presentation lifetime, independent of the callback capability.
    #[serde(skip)]
    pub view_generation: u64,
    pub kind: String,
    pub props: Value,
    pub children: Vec<Node>,
    pub enabled: bool,
    pub errors: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub notices: Vec<Notice>,
}

// Only fields declared as DynamicString or DynamicBoolean accept these
// conversions. In particular, slider values and action data stay typed.
fn coerce_property(kind: &str, field: &str, value: &mut Value) {
    fn string(value: &mut Value) {
        if let Some(std::borrow::Cow::Owned(text)) = dynamic_string(value) {
            *value = Value::String(text);
        }
    }
    match (kind, field) {
        (_, "text" | "label" | "placeholder" | "description" | "url" | "posterUrl")
        | ("TextField", "value")
        | ("DateTimeInput", "value") => string(value),
        ("CheckBox", "value") => *value = Value::Bool(boolean(value)),
        (_, "accessibility") => {
            for key in ["label", "description"] {
                if let Some(text) = value.get_mut(key) {
                    string(text);
                }
            }
            if let Some(hidden) = value.get_mut("hidden") {
                *hidden = Value::Bool(boolean(hidden));
            }
        }
        ("Icon", "name") => {
            if let Some(path) = value.get_mut("svgPath") {
                string(path);
            }
        }
        ("Tabs", "tabs") | ("ChoicePicker", "options") => {
            let key = if field == "tabs" { "title" } else { "label" };
            if let Some(items) = value.as_array_mut() {
                for item in items {
                    string(&mut item[key]);
                }
            }
        }
        _ => {}
    }
}

impl Node {
    /// The structural part starts at /root. Producer-ID collisions
    /// append # to the callback only, outside the escaped occurrence key.
    pub fn view_key(&self) -> (u64, &str) {
        let path = self
            .key
            .split_once('/')
            .map_or(self.key.as_str(), |(_, k)| k);
        (self.view_generation, path.trim_end_matches('#'))
    }

    /// Stable widget identity for adapters that require string IDs.
    pub fn view_id(&self) -> String {
        let (generation, path) = self.view_key();
        format!("@{generation}/{path}")
    }

    // Reuse only the edited control and its layout chain. GPUI and ImGui
    // scope child IDs by their ancestors. Buttons never inherit a held press.
    fn inherit_editor(&mut self, old: &Node, key: &str) -> Option<String> {
        let path = self.view_key().1;
        if old.view_key().1 != path
            || self.kind != old.kind
            || self.id != old.id
            || self.kind == "Button"
        {
            return None;
        }
        let suffix = key.strip_prefix(path)?;
        let callback = if suffix.is_empty() {
            self.key.clone()
        } else {
            suffix.strip_prefix('/')?;
            self.children
                .iter_mut()
                .zip(&old.children)
                .find_map(|(child, before)| child.inherit_editor(before, key))?
        };
        self.view_generation = old.view_generation;
        Some(callback)
    }

    /// Marker for a visible, zero-based list item.
    pub fn list_marker(&self, index: usize) -> Option<String> {
        if self.kind != "List" || self.children.get(index)?.kind == "Missing" {
            return None;
        }
        match self.props["listStyle"].as_str()? {
            "ordered" => Some(format!("{}.", index + 1)),
            "unordered" => Some("•".into()),
            _ => None,
        }
    }

    pub(super) fn items(&self, items: &mut Vec<Item>) {
        match self.kind.as_str() {
            "Text" => items.push(Item::Text {
                text: self.props["text"].as_str().unwrap_or("").into(),
            }),
            "Button" => {
                if let Some(child) = self.children.first().filter(|n| n.kind != "Missing") {
                    items.push(Item::Button {
                        id: self.id.clone(),
                        label: child.props["text"].as_str().unwrap_or("").into(),
                    })
                }
            }
            _ => self.children.iter().for_each(|n| n.items(items)),
        }
    }
}

pub(super) enum Interaction {
    Event {
        id: String,
        name: String,
        context: Value,
        user_message: Option<String>,
    },
    Local {
        url: Option<String>,
    },
    Input {
        id: String,
        kind: String,
        path: Option<String>,
        scope: String,
        props: Value,
    },
}
enum Alias {
    Instance(String),
    Component(String),
    Ambiguous,
}

// Keep one declaration per producer ID, even when it has many mounted
// occurrences. Disabled buttons also need identities to prevent key reuse.
#[derive(Default)]
struct Mounts {
    rows: HashMap<String, String>,
    actions: HashMap<String, Value>,
    widgets: HashMap<String, String>,
    targets: HashMap<String, Target>,
}
#[derive(PartialEq)]
struct Target {
    kind: String,
    scope: String,
    path: Option<String>,
}

#[derive(Clone)]
pub(super) struct LocalEdit {
    pub component: String,
    pub value: Value,
    pub ownership: Ownership,
}

pub(super) struct Surface {
    pub snapshot: Arc<A2uiSnapshot>,
    pub drafts: Drafts,
    pub root: Option<Node>,
    pub version: String,
    pub theme: Value,
    pub generation: u64,
    pub local: HashMap<String, LocalEdit>,
    interactions: HashMap<String, Interaction>,
    aliases: HashMap<String, Alias>,
    templates: HashMap<String, Template>,
    mounts: Mounts,
}

impl Surface {
    // Adding a sibling or changing a slider grid keeps keyboard focus. If an
    // occurrence disappears, changing generation prevents later key reuse.
    pub fn preserves_mounts(&self, previous: &Self) -> bool {
        self.templates == previous.templates
            && self.mounts.widgets == previous.mounts.widgets
            && previous
                .mounts
                .targets
                .iter()
                .all(|(key, target)| self.mounts.targets.get(key) == Some(target))
            && previous
                .mounts
                .actions
                .iter()
                .all(|(id, action)| self.mounts.actions.get(id) == Some(action))
    }

    // Hiding a form for confirmation keeps its edits. Redirecting a
    // mounted template to another collection replaces its row owners.
    pub fn discard_replaced_scopes(
        &mut self,
        previous: &Self,
        id: &str,
        reset: &mut BTreeSet<String>,
    ) -> Result<bool, String> {
        let previous_local = self.local.len();
        self.local.retain(|key, _| {
            previous.mounts.targets.get(key) == self.mounts.targets.get(key)
                && enclosing_templates(&previous.templates, key)
                    .eq(enclosing_templates(&self.templates, key))
        });
        // Only a redirected template changes ownership. Hiding an editor
        // while a different list still edits the same path is not a rebind.
        let templates = self
            .templates
            .values()
            .map(|t| ((t.component.as_str(), t.scope.as_str()), t.path.as_str()))
            .collect();
        let discarded = self.drafts.discard_rebound_inputs(&templates);
        if discarded {
            let views = self.drafts.settle_owners(
                self.snapshot.data_model(id).unwrap_or(&Value::Null),
                previous.snapshot.data_model(id).unwrap_or(&Value::Null),
                &previous.drafts,
                None,
                reset,
                &previous.displayed_owners(),
            )?;
            previous.retain_local(
                &mut self.local,
                &self.drafts,
                self.snapshot.data_model(id).unwrap_or(&json!({})),
                reset,
                None,
            );
            reset.extend(views);
        }
        Ok(discarded || previous_local != self.local.len())
    }

    // If there are buttons, their expressions can read through arbitrary
    // ancestors. Revoke conservatively, independently of the view lifetime.
    pub fn revokes_callbacks(&self, reset: &BTreeSet<String>) -> bool {
        !reset.is_empty()
            && (reset.contains("")
                || !self.mounts.actions.is_empty()
                || self
                    .templates
                    .values()
                    .any(|t| crate::drafts::overlaps(reset, &t.path))
                || self.mounts.targets.values().any(|t| {
                    t.path
                        .as_ref()
                        .is_some_and(|p| crate::drafts::overlaps(reset, p))
                }))
    }

    pub fn revokes_row_callbacks(&self, path: &str, scope: &str) -> bool {
        (path != scope && self.drafts.replaces_owner(path))
            || self.templates.values().any(|template| {
                let rows = &template.path;
                crate::drafts::covers(path, rows)
                    || (path != scope
                        && path
                            .rsplit_once('/')
                            .is_some_and(|(parent, _)| parent == rows))
            })
    }

    pub fn displayed_owners(&self) -> crate::drafts::DisplayedOwners<'_> {
        crate::drafts::DisplayedOwners {
            rows: self.mounted_rows().collect(),
            targets: self
                .mounts
                .targets
                .values()
                .filter_map(|target| target.path.as_deref())
                .collect(),
        }
    }

    pub fn mounted_rows(&self) -> impl Iterator<Item = &str> + Clone {
        self.mounts.rows.values().map(String::as_str)
    }

    pub fn input_templates(&self, key: &str) -> Vec<Template> {
        enclosing_templates(&self.templates, key).cloned().collect()
    }

    pub fn input_scopes<'a>(&'a self, key: &'a str) -> impl Iterator<Item = &'a str> {
        self.input_scope(key)
            .into_iter()
            .chain(enclosing_templates(&self.templates, key).map(|t| t.scope.as_str()))
    }

    pub fn local_ownerships(&self) -> impl Iterator<Item = &Ownership> {
        self.local.values().map(|edit| &edit.ownership)
    }

    pub fn changes_identity(&self, confirmed: &Value, path: &str, value: &Value) -> bool {
        self.drafts
            .changes_identity(confirmed, path, value, self.local_ownerships())
    }

    pub fn retain_local(
        &self,
        local: &mut HashMap<String, LocalEdit>,
        next: &Drafts,
        confirmed: &Value,
        reset: &BTreeSet<String>,
        changed_record: Option<&RecordChange>,
    ) {
        local.retain(|key, edit| {
            edit.ownership.release_confirmed_id(changed_record);
            let record = edit.ownership.replaced_record(changed_record);
            !self.input_scopes(key).any(|scope| {
                crate::drafts::invalidated(reset, scope)
                    || record.is_some_and(|path| crate::drafts::covers(path, scope))
            }) && next.preserves_ids(&self.drafts, confirmed, &edit.ownership)
        });
    }

    pub fn retain_editor(&mut self, old: &Self, key: &str) -> Option<String> {
        if self.mounts.targets.get(key)? != old.mounts.targets.get(key)?
            || !enclosing_templates(&self.templates, key)
                .eq(enclosing_templates(&old.templates, key))
        {
            return None;
        }
        self.root
            .as_mut()?
            .inherit_editor(old.root.as_ref()?, key.strip_prefix('/')?)
    }

    // A reset may revoke callbacks in one branch. Preserve view state on
    // other branches, matching siblings by occurrence even after reordering.
    pub fn inherit_views(&mut self, previous: &Surface, reset: &BTreeSet<String>) {
        fn visit(
            node: &mut Node,
            old: &Node,
            templates: &HashMap<String, Template>,
            mounts: &Mounts,
            prior: &Surface,
            reset: &BTreeSet<String>,
        ) {
            if node.kind != old.kind
                || node.id != old.id
                || (node.kind == "Button" && node.key != old.key)
            {
                return;
            }
            let key = format!("/{}", node.view_key().1);
            let template = templates.get(&key);
            if template != prior.templates.get(&key)
                || mounts
                    .rows
                    .get(&key)
                    .is_some_and(|scope| crate::drafts::invalidated(reset, scope))
            {
                return;
            }
            // Never transfer a held press to a different action. Input focus
            // can survive callback revocation if its own binding is unchanged.
            if let Some(target) = mounts.targets.get(&key) {
                if Some(target) != prior.mounts.targets.get(&key)
                    || target
                        .path
                        .as_ref()
                        .is_some_and(|path| crate::drafts::overlaps(reset, path))
                    || mounts.actions.get(&node.id) != prior.mounts.actions.get(&node.id)
                {
                    return;
                }
            } else if node.children.is_empty() {
                match node.kind.as_str() {
                    "Tabs" | "Modal" => {}
                    "Video" | "AudioPlayer" | "Image" if node.props["url"] == old.props["url"] => {}
                    _ => return,
                }
            }
            node.view_generation = old.view_generation;
            let siblings: HashMap<_, _> = old
                .children
                .iter()
                .map(|child| (child.view_key().1, child))
                .collect();
            for child in &mut node.children {
                if let Some(before) = siblings.get(child.view_key().1) {
                    visit(child, before, templates, mounts, prior, reset);
                }
            }
        }
        if !reset.contains("")
            && let (Some(node), Some(old)) = (&mut self.root, &previous.root)
        {
            visit(node, old, &self.templates, &self.mounts, previous, reset);
        }
    }

    pub fn input_scope(&self, key: &str) -> Option<&str> {
        match self.interactions.get(key)? {
            Interaction::Input { scope, .. } => Some(scope),
            _ => None,
        }
    }

    pub fn find(&self, key: &str, instance_only: bool) -> Option<(&str, &Interaction)> {
        let instance = match self.aliases.get(key)? {
            Alias::Instance(key) => key,
            Alias::Component(key) if !instance_only => key,
            _ => return None,
        };
        self.interactions
            .get_key_value(instance)
            .map(|(k, v)| (k.as_str(), v))
    }
    pub fn compile(
        snapshot: Arc<A2uiSnapshot>,
        mut drafts: Drafts,
        generation: u64,
        view_generation: u64,
        mut local: HashMap<String, LocalEdit>,
        settings: &Settings,
    ) -> Result<Self, String> {
        let mut defs = HashMap::new();
        let mut model = Some(json!({}));
        let mut create = Value::Null;
        for mut msg in snapshot.messages() {
            if msg.get("createSurface").is_some() {
                create = msg;
            } else if let Some(update) = msg.get_mut("updateDataModel") {
                model = update.get_mut("value").map(Value::take);
            } else if let Some(batch) = msg
                .pointer_mut("/updateComponents/components")
                .and_then(Value::as_array_mut)
            {
                for wire in batch {
                    defs.insert(
                        wire["id"].as_str().unwrap().to_owned(),
                        crate::schema::view_props(wire.take()),
                    );
                }
            }
        }
        let confirmed = create["createSurface"]["surfaceId"]
            .as_str()
            .and_then(|id| snapshot.data_model(id));
        let model = model.map(|root| drafts.compose(root)).transpose()?;
        let mut builder = Builder {
            generation,
            view_generation,
            drafts: &drafts,
            bindings: BTreeSet::new(),
            blocked: BTreeSet::new(),
            reads: HashMap::new(),
            defs: &defs,
            model: model.as_ref(),
            confirmed,
            settings,
            local: &local,
            interactions: HashMap::new(),
            aliases: HashMap::new(),
            templates: HashMap::new(),
            mounts: Mounts::default(),
            ancestors: HashSet::new(),
            remaining: 100_000,
        };
        let mut root = if defs.contains_key("root") {
            Some(builder.visit("root", "/root".to_owned(), "", None, &Value::Null)?)
        } else {
            None
        };
        let Builder {
            mut interactions,
            aliases,
            templates,
            mounts,
            bindings,
            mut blocked,
            reads,
            ..
        } = builder;
        let sources = templates.iter().map(|(key, template)| {
            std::iter::once(template)
                .chain(enclosing_templates(&templates, key))
                .cloned()
                .collect()
        });
        drafts.set_collections(sources, &defs, model.as_ref());
        let body = &create["createSurface"];
        let confirmed = snapshot
            .data_model(body["surfaceId"].as_str().unwrap_or_default())
            .unwrap_or(&Value::Null);
        drafts.capture_vacant_rows(
            confirmed,
            model.as_ref(),
            mounts.rows.values().map(String::as_str),
        );
        drafts.revalidate_hidden(
            bindings,
            confirmed,
            &defs,
            model.as_ref(),
            settings,
            &mut blocked,
        )?;
        // A button may be visited before the field it submits. Finish all
        // checks before publishing either the tree or the interaction map.
        if !blocked.is_empty()
            && let Some(root) = &mut root
        {
            let mut pending = vec![root];
            while let Some(node) = pending.pop() {
                if let Some(Alias::Instance(key)) = aliases.get(&node.key)
                    && reads.get(key).is_some_and(|paths| {
                        paths.iter().any(|p| crate::drafts::overlaps(&blocked, p))
                    })
                {
                    node.enabled = false;
                    interactions.remove(key);
                }
                pending.extend(&mut node.children);
            }
        }
        local.retain(|k, _| interactions.contains_key(k));
        let mut theme = body
            .pointer("/metadata/extensions/omochiTheme")
            .cloned()
            .unwrap_or_else(|| json!({}));
        if let Some(icon) = theme.get_mut("iconUrl") {
            *icon = icon
                .as_str()
                .and_then(|s| settings.media_url(s))
                .map(Value::String)
                .unwrap_or_default();
        }
        Ok(Self {
            snapshot,
            drafts,
            root,
            version: create["version"].as_str().unwrap_or("1.0").into(),
            theme,
            generation,
            local,
            interactions,
            aliases,
            templates,
            mounts,
        })
    }
}

struct Builder<'a> {
    drafts: &'a Drafts,
    bindings: BTreeSet<crate::drafts::Binding>,
    blocked: BTreeSet<String>,
    reads: HashMap<String, HashSet<String>>,
    generation: u64,
    view_generation: u64,
    defs: &'a HashMap<String, crate::schema::ViewProps>,
    model: Option<&'a Value>,
    confirmed: Option<&'a Value>,
    settings: &'a Settings,
    local: &'a HashMap<String, LocalEdit>,
    interactions: HashMap<String, Interaction>,
    aliases: HashMap<String, Alias>,
    templates: HashMap<String, Template>,
    mounts: Mounts,
    ancestors: HashSet<String>,
    remaining: usize,
}

fn enclosing_templates<'a>(
    templates: &'a HashMap<String, Template>,
    key: &'a str,
) -> impl Iterator<Item = &'a Template> {
    key.rmatch_indices('/')
        .filter_map(|(end, _)| templates.get(&key[..end]))
}

impl Builder<'_> {
    fn callback_key(&self, key: &str, revision: usize) -> String {
        let mut public_key = if revision == 0 {
            format!("@{}{key}", self.generation)
        } else {
            format!("@{}.{revision}{key}", self.generation)
        };
        while self.defs.contains_key(&public_key) {
            public_key.push('#');
        }
        public_key
    }

    fn visit(
        &mut self,
        id: &str,
        key: String,
        scope: &str,
        index: Option<usize>,
        parent_accessibility: &Value,
    ) -> Result<Node, String> {
        self.remaining = self
            .remaining
            .checked_sub(1)
            .ok_or("expanded panel exceeds component limit")?;
        if self.ancestors.len() >= 128 || key.len() > 16384 {
            return Err("expanded panel exceeds nesting limit".into());
        }
        // Generated keys end in a digit (or /root). A trailing # disambiguates
        // a producer ID without colliding with another generated sibling key.
        // Only host callbacks carry the generation. Local widget state keeps
        // its structural key until the owning component is replaced.
        let mut node = Node {
            id: id.into(),
            key: self.callback_key(&key, 0),
            view_generation: self.view_generation,
            kind: "Missing".into(),
            props: json!({}),
            children: Vec::new(),
            enabled: false,
            errors: Vec::new(),
            notices: Vec::new(),
        };
        let Some(definition) = self.defs.get(id) else {
            return Ok(node);
        };
        // A parent-only update can move an existing child out of a
        // template. Validate every reachable occurrence before committing.
        if index.is_none() && definition.uses_index {
            return Err(format!("@index outside a template in component {id}"));
        }
        let wire = &definition.fields;
        if !self.ancestors.insert(id.into()) {
            return Err(format!("cycle in component tree: {id}"));
        }
        node.kind = wire["component"].as_str().unwrap().into();
        if matches!(node.kind.as_str(), "Tabs" | "Modal") {
            self.mounts.widgets.insert(key.clone(), node.kind.clone());
        }
        let ctx = Context {
            reads: None,
            index,
            model: self.model,
            scope,
            settings: self.settings,
        };
        for (field, expr) in wire.as_object().unwrap() {
            if matches!(
                field.as_str(),
                "id" | "component"
                    | "child"
                    | "children"
                    | "trigger"
                    | "content"
                    | "action"
                    | "checks"
            ) {
                continue;
            }
            let mut resolved = ctx.property(expr);
            coerce_property(&node.kind, field, &mut resolved);
            node.props[field] = resolved;
        }
        // Resolve on each mounted instance. Some hosts render descendants
        // (notably modal contents) in a separate accessibility tree.
        if parent_accessibility["hidden"] == true {
            node.props["accessibility"]["hidden"] = json!(true);
        }
        if node.props["accessibility"]["live"].is_null()
            && let Some(live) = parent_accessibility.get("live")
        {
            node.props["accessibility"]["live"] = live.clone();
        }
        if let Some(edit) = self.local.get(&key)
            && !self.drafts.hidden_owner(
                None,
                &edit.ownership,
                std::iter::once(scope)
                    .chain(enclosing_templates(&self.templates, &key).map(|t| t.scope.as_str())),
                self.confirmed.unwrap_or(&Value::Null),
                |path| self.model.and_then(|model| model.pointer(path)),
            )
        {
            node.props["value"] = edit.value.clone();
        }
        for field in ["url", "posterUrl"] {
            let Some(url) = node.props.get_mut(field) else {
                continue;
            };
            *url = url
                .as_str()
                .and_then(|u| self.settings.media_url(u))
                .map(Value::String)
                .unwrap_or_default();
        }
        if let Some(checks) = wire["checks"].as_array() {
            for check in checks {
                let condition = &check["condition"];
                let result = ctx.check(condition);
                if !boolean(&result) {
                    let explicit = check["message"].as_str();
                    let returned = result["message"].as_str();
                    let message = if condition.get("path").is_some() {
                        returned.or(explicit)
                    } else {
                        explicit.or(returned)
                    };
                    let message = message.unwrap_or("Invalid value").to_owned();
                    match result["severity"].as_str() {
                        Some(level @ ("info" | "warning")) if result["valid"] == false => {
                            node.notices.push(Notice {
                                severity: level.to_owned(),
                                message,
                            });
                        }
                        _ => node.errors.push(message),
                    }
                }
            }
        }
        let mut occurrences = HashMap::new();
        let mut add = |this: &mut Self,
                       child: &str,
                       scope: &str,
                       index: Option<usize>,
                       row: Option<&str>|
         -> Result<(), String> {
            let count = occurrences.entry(child.to_owned()).or_insert(0usize);
            let escaped = child
                .replace('~', "~0")
                .replace('/', "~1")
                .replace('#', "~2");
            let key = match row {
                // Map rows follow their escaped member, independently of
                // their current display index and numeric-looking names.
                Some(member) => format!("{key}/{escaped}#m{}", member.replace('#', "~2")),
                None => format!("{key}/{escaped}#{}", *count),
            };
            *count += 1;
            if wire["children"].is_object() {
                this.mounts.rows.insert(key.clone(), scope.to_owned());
            }
            node.children.push(this.visit(
                child,
                key,
                scope,
                index,
                &node.props["accessibility"],
            )?);
            Ok(())
        };
        match node.kind.as_str() {
            "Column" | "Row" | "List" => {
                let children = &wire["children"];
                if let Some(array) = children.as_array() {
                    for child in array {
                        add(self, child.as_str().unwrap(), scope, index, None)?;
                    }
                } else {
                    let path = absolute(scope, children["path"].as_str().unwrap());
                    self.templates.insert(
                        key.clone(),
                        Template {
                            component: id.into(),
                            scope: scope.to_owned(),
                            path: path.clone(),
                        },
                    );
                    let child = children["componentId"].as_str().unwrap();
                    match ctx.lookup(&path) {
                        Some(Value::Array(rows)) => {
                            for i in 0..rows.len() {
                                add(self, child, &format!("{path}/{i}"), Some(i), None)?;
                            }
                        }
                        Some(Value::Object(rows)) => {
                            for (i, member) in crate::expressions::map_rows(rows) {
                                add(
                                    self,
                                    child,
                                    &format!("{path}/{member}"),
                                    Some(i),
                                    Some(&member),
                                )?;
                            }
                        }
                        _ => {}
                    }
                }
            }
            "Tabs" => {
                for tab in wire["tabs"].as_array().unwrap() {
                    add(self, tab["child"].as_str().unwrap(), scope, index, None)?;
                }
            }
            "Modal" => {
                for field in ["trigger", "content"] {
                    add(self, wire[field].as_str().unwrap(), scope, index, None)?;
                }
            }
            "Card" | "Button" => add(self, wire["child"].as_str().unwrap(), scope, index, None)?,
            _ => {}
        }
        node.enabled = true;
        let interaction = match node.kind.as_str() {
            "Button" => {
                let reads = std::cell::RefCell::default();
                let ctx = Context {
                    reads: Some(&reads),
                    ..ctx
                };
                let action = &wire["action"];
                self.mounts
                    .actions
                    .entry(id.to_owned())
                    .or_insert_with(|| action.clone());
                self.mounts.targets.insert(
                    key.clone(),
                    Target {
                        kind: node.kind.clone(),
                        scope: scope.to_owned(),
                        path: None,
                    },
                );
                let interaction = if !node.errors.is_empty() || node.children[0].kind == "Missing" {
                    None
                } else if let Some(event) = action.get("event") {
                    event
                        .get("context")
                        .map_or_else(|| Some(json!({})), |v| ctx.fields(v))
                        .and_then(|context| {
                            // A missing summary binding is optional. A failed
                            // call is an evaluation error, just as in context.
                            let summary = &event["userMessage"];
                            let user_message = match ctx.eval(summary) {
                                Some(value) => dynamic_string(&value)
                                    .filter(|text| !text.is_empty())
                                    .map(std::borrow::Cow::into_owned),
                                None if summary.get("call").is_some() => return None,
                                None => None,
                            };
                            Some(Interaction::Event {
                                user_message,
                                id: id.into(),
                                name: event["name"].as_str().unwrap().into(),
                                context,
                            })
                        })
                } else {
                    let f = &action["functionCall"];
                    if f["call"] == "openUrl" {
                        ctx.eval(&f["args"]["url"])
                            .and_then(|v| {
                                resolve_url(v.as_str()?, self.settings.base.as_ref(), false)
                            })
                            .map(|url| Interaction::Local { url: Some(url) })
                    } else {
                        ctx.eval(f).map(|_| Interaction::Local { url: None })
                    }
                };
                let scopes: Vec<_> = std::iter::once(scope)
                    .chain(enclosing_templates(&self.templates, &key).map(|t| t.scope.as_str()))
                    .filter(|s| !s.is_empty())
                    .collect();
                let interaction = interaction.filter(|_| {
                    !reads.borrow().iter().any(|path| {
                        self.drafts.foreign_input(
                            path,
                            &scopes,
                            self.confirmed.unwrap_or(&Value::Null),
                            self.model.unwrap_or(&Value::Null),
                        )
                    })
                });
                if !reads.borrow().is_empty() {
                    self.reads.insert(key.clone(), reads.into_inner());
                }
                node.enabled = interaction.is_some();
                interaction
            }
            "CheckBox" | "Slider" | "TextField" | "ChoicePicker" | "DateTimeInput" => {
                if node.kind == "DateTimeInput" {
                    let (date, time) = crate::datetime::mode(&node.props);
                    node.props["enableDate"] = date.into();
                    node.props["enableTime"] = time.into();
                }
                let value = &wire["value"];
                let path = value["path"].as_str().map(|p| absolute(scope, p));
                self.mounts.targets.insert(
                    key.clone(),
                    Target {
                        kind: node.kind.clone(),
                        scope: scope.to_owned(),
                        path: path.clone(),
                    },
                );
                if let Some(path) = &path
                    && crate::inputs::constrained(&node.kind, &node.props)
                {
                    // Current constraints apply to confirmed values as well as
                    // edits. Only an edit carries its rules into a hidden view.
                    if self.drafts.touches(path) {
                        self.bindings.insert(crate::drafts::Binding {
                            templates: enclosing_templates(&self.templates, &key)
                                .cloned()
                                .collect(),
                            path: path.clone(),
                            component: id.to_owned(),
                            scope: scope.to_owned(),
                        });
                    }
                    if !crate::inputs::accepts(&node.kind, &node.props, ctx.lookup(path)) {
                        self.blocked.insert(path.clone());
                        node.errors
                            .push("Value no longer satisfies the input constraints".into());
                    }
                }
                node.enabled = value.get("call").is_none();
                node.enabled.then(|| Interaction::Input {
                    id: id.into(),
                    kind: node.kind.clone(),
                    props: node.props.clone(),
                    scope: scope.to_owned(),
                    path,
                })
            }
            _ => None,
        };
        self.aliases
            .entry(id.into())
            .and_modify(|alias| *alias = Alias::Ambiguous)
            .or_insert_with(|| Alias::Component(key.clone()));
        if let Some(interaction) = interaction {
            // Named rows can disappear without moving any sibling callback.
            // A control can still depend on one through an absolute binding.
            let revision = self.drafts.callback_revision(
                std::iter::once(scope)
                    .chain(enclosing_templates(&self.templates, &key).map(|t| t.scope.as_str()))
                    .chain(
                        self.mounts
                            .targets
                            .get(&key)
                            .and_then(|t| t.path.as_deref()),
                    )
                    .chain(
                        self.reads
                            .get(&key)
                            .into_iter()
                            .flatten()
                            .map(String::as_str),
                    ),
            );
            if revision != 0 {
                node.key = self.callback_key(&key, revision);
            }
            self.aliases
                .insert(node.key.clone(), Alias::Instance(key.clone()));
            self.interactions.insert(key, interaction);
        }
        self.ancestors.remove(id);
        Ok(node)
    }
}
