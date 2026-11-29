//! Transport-independent A2UI v0.9 and v0.9.1 Basic Catalog client.
mod expressions;
mod inputs;
pub use inputs::{parse_input_datetime, parse_zoned_datetime};
mod intl;
mod schema;
mod text;
mod tree;
pub use text::{TextRun, TextStyle, text_runs};

use chrono::{SecondsFormat, Utc};
use indexmap::IndexMap;
use omochi_ui::data_path;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    ops::Deref,
    sync::{Arc, RwLock},
};
pub use tree::Node;
use tree::{Interaction, Surface};
use url::Url;

pub const BASIC_CATALOG: &str = "https://a2ui.org/specification/v0_9/catalogs/basic/catalog.json";
const BASIC: &str = BASIC_CATALOG;
pub const MIME_TYPE: &str = "application/a2ui+json";

/// Legacy text/button projection. New hosts should consume the hierarchical tree.
#[derive(Debug)]
pub enum Item {
    Text { text: String },
    Button { id: String, label: String },
}

#[derive(Clone)]
struct Settings {
    network_media: bool,
    base: Option<Url>,
    locale: icu_locale_core::Locale,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            network_media: true,
            base: None,
            locale: sys_locale::get_locale()
                .and_then(|s| s.parse().ok())
                .unwrap_or_else(|| "en-US".parse().unwrap()),
        }
    }
}
#[derive(Default)]
struct State {
    surfaces: IndexMap<String, Surface>,
    settings: Settings,
    next_generation: u64,
}
#[derive(Clone, Default)]
pub struct PanelHandle(Arc<RwLock<State>>);
#[derive(Default)]
pub struct Panel {
    handle: PanelHandle,
    items: HashMap<String, Vec<Item>>,
}
impl Deref for Panel {
    type Target = PanelHandle;
    fn deref(&self) -> &PanelHandle {
        &self.handle
    }
}

fn validate_theme(value: &Value) -> Result<(), String> {
    let theme = value.as_object().ok_or("expected theme object")?;
    if let Some(color) = theme.get("primaryColor") {
        let hex = color.as_str().and_then(|color| color.strip_prefix('#'));
        if !hex.is_some_and(|digits| {
            digits.len() == 6 && digits.bytes().all(|b| b.is_ascii_hexdigit())
        }) {
            return Err("theme.primaryColor must be a six-digit hexadecimal color".into());
        }
    }
    if let Some(icon) = theme.get("iconUrl") {
        let uri = icon.as_str().ok_or("theme.iconUrl must be a string")?;
        fluent_uri::Uri::parse(uri).map_err(|_| "theme.iconUrl must be an absolute URI")?;
    }
    if theme
        .get("agentDisplayName")
        .is_some_and(|name| !name.is_string())
    {
        return Err("theme.agentDisplayName must be a string".into());
    }
    Ok(())
}

impl Settings {
    fn media_url(&self, raw: &str) -> Option<String> {
        expressions::resolve_url(raw, self.base.as_ref(), true).filter(|url| {
            self.network_media
                || url
                    .get(..5)
                    .is_some_and(|s| s.eq_ignore_ascii_case("data:"))
        })
    }
}

impl Panel {
    pub fn apply_json(&mut self, message: &str) -> Result<(), String> {
        let value = serde_json::from_str(message).map_err(|e| e.to_string())?;
        self.apply(&value)
    }

    /// Validate and materialize a single message atomically. On error keep the last usable panel.
    pub fn apply(&mut self, message: &Value) -> Result<(), String> {
        if !matches!(message["version"].as_str(), Some("v0.9" | "v0.9.1")) {
            return Err("expected A2UI v0.9 or v0.9.1".into());
        }
        let kinds: [(&str, &[&str]); 4] = [
            (
                "createSurface",
                &["surfaceId", "catalogId", "theme", "sendDataModel"],
            ),
            ("updateComponents", &["surfaceId", "components"]),
            ("updateDataModel", &["surfaceId", "path", "value"]),
            ("deleteSurface", &["surfaceId"]),
        ];
        let envelope = message
            .as_object()
            .ok_or("expected a server message object")?;
        if envelope.len() != 2 {
            return Err("expected only version and one server message".into());
        }
        let (kind, fields) = kinds
            .into_iter()
            .find(|(kind, _)| envelope.contains_key(*kind))
            .ok_or("missing server message")?;
        let body = &message[kind];
        let object = body.as_object().ok_or("expected a server message body")?;
        if let Some(key) = object.keys().find(|key| !fields.contains(&key.as_str())) {
            return Err(format!("unexpected {kind} field: {key}"));
        }
        let id = body["surfaceId"]
            .as_str()
            .filter(|id| !id.is_empty())
            .ok_or("expected nonempty string surfaceId")?;
        let mut state = self.handle.0.write().unwrap();
        if kind == "deleteSurface" {
            self.items.remove(id);
            state.surfaces.shift_remove(id);
            return Ok(());
        }
        if kind == "createSurface" {
            if body["catalogId"] != BASIC {
                return Err("expected v0.9 Basic Catalog".into());
            }
            if let Some(theme) = object.get("theme") {
                validate_theme(theme)?;
            }
            if object.get("sendDataModel").is_some_and(|v| !v.is_boolean()) {
                return Err("expected boolean sendDataModel".into());
            }
        }

        let existing = state.surfaces.get(id);
        if kind == "updateComponents" {
            let batch = body["components"]
                .as_array()
                .ok_or("expected component array")?;
            if batch.is_empty() {
                return Err("expected at least one component".into());
            }
            let empty = Default::default();
            let snapshot = existing.map_or(&empty, |s| &s.snapshot);
            for value in snapshot.resolved_components(id, batch) {
                let id = value["id"].as_str().ok_or("expected string component id")?;
                schema::validate(&value).map_err(|e| format!("component {id}: {e}"))?;
            }
        }
        data_path::validate(message).map_err(|e| e.to_string())?;
        let mut snapshot = existing.map(|s| s.snapshot.clone()).unwrap_or_default();
        snapshot.apply(message).map_err(|e| e.to_string())?;
        let mut local = existing.map(|s| s.local.clone()).unwrap_or_default();
        if let Some(batch) = body["components"].as_array() {
            local.retain(|_, (component, _)| {
                !batch
                    .iter()
                    .any(|wire| wire["id"].as_str() == Some(component))
            });
        }
        let generation = existing
            .map(|s| s.generation)
            .unwrap_or(state.next_generation);
        let surface = Surface::compile(snapshot, generation, local, &state.settings)?;
        if kind == "createSurface" {
            state.next_generation += 1;
        }
        let mut items = Vec::new();
        if let Some(root) = &surface.root {
            root.items(&mut items);
        }
        self.items.insert(id.into(), items);
        state.surfaces.insert(id.into(), surface);
        Ok(())
    }

    /// Return a protocol error suitable for a producer when a server update fails.
    pub fn apply_with_feedback(&mut self, message: &Value) -> Result<(), Value> {
        self.apply(message).map_err(|error| {
            let kind = [
                "createSurface",
                "updateComponents",
                "updateDataModel",
                "deleteSurface",
            ]
            .into_iter()
            .find(|k| message.get(k).is_some());
            let body = kind.and_then(|k| message.get(k));
            let surface = body.and_then(|b| b["surfaceId"].as_str()).unwrap_or("");
            let mut path = String::new();
            if let Some(batch) = body.and_then(|b| b["components"].as_array()) {
                let state = self.handle.0.read().unwrap();
                let empty = Default::default();
                let snapshot = state.surfaces.get(surface).map_or(&empty, |s| &s.snapshot);
                for (i, component) in snapshot.resolved_components(surface, batch).enumerate() {
                    if let Err((field, _)) = schema::diagnose(&component) {
                        path = format!("/components/{i}{field}");
                        break;
                    }
                }
            }
            let mut feedback = self.client_error(surface, "VALIDATION_FAILED", &path, &error);
            if let Some(version @ ("v0.9" | "v0.9.1")) = message["version"].as_str() {
                feedback["version"] = json!(version);
                if let Some(meta) = feedback.pointer_mut("/metadata/a2uiClientDataModel/version") {
                    *meta = json!(version);
                }
            }
            feedback
        })
    }
    pub fn handle(&self) -> PanelHandle {
        self.handle.clone()
    }
    pub fn items(&self, surface: &str) -> &[Item] {
        self.items
            .get(surface)
            .map(Vec::as_slice)
            .unwrap_or_default()
    }
    pub fn capabilities() -> Value {
        json!({"v0.9":{"supportedCatalogIds":[BASIC]},"v0.9.1":{"supportedCatalogIds":[BASIC]}})
    }
    /// Configure whether resolved media and theme resources may use the network.
    pub fn set_network_media(&mut self, allowed: bool) -> Result<(), String> {
        self.configure(|s| s.network_media = allowed)
    }
    /// Set the origin for relative catalog URLs. Pass an empty string to clear it.
    pub fn set_base_url(&mut self, base: &str) -> Result<(), String> {
        let base = if base.is_empty() {
            None
        } else {
            Some(
                expressions::resolve_url(base, None, false)
                    .ok_or("expected an absolute HTTP(S) base URL")?
                    .parse()
                    .map_err(|_| "invalid base URL")?,
            )
        };
        self.configure(|s| s.base = base)
    }
    pub fn set_locale(&mut self, locale: &str) -> Result<(), String> {
        let locale = locale.parse().map_err(|_| "invalid BCP 47 locale")?;
        self.configure(|s| s.locale = locale)
    }
    fn configure(&mut self, change: impl FnOnce(&mut Settings)) -> Result<(), String> {
        let mut state = self.handle.0.write().unwrap();
        let mut settings = state.settings.clone();
        change(&mut settings);
        let rebuilt = state
            .surfaces
            .iter()
            .map(|(id, s)| {
                Ok((
                    id.clone(),
                    Surface::compile(s.snapshot.clone(), s.generation, s.local.clone(), &settings)?,
                ))
            })
            .collect::<Result<IndexMap<_, _>, String>>()?;
        self.items = rebuilt
            .iter()
            .map(|(id, s)| {
                let mut items = Vec::new();
                if let Some(n) = &s.root {
                    n.items(&mut items);
                }
                (id.clone(), items)
            })
            .collect();
        state.surfaces = rebuilt;
        state.settings = settings;
        Ok(())
    }
}
impl State {
    fn attach_models(&self, message: &mut Value, version: &str) {
        let models: BTreeMap<_, _> = self
            .surfaces
            .iter()
            .filter(|(_, s)| s.send_model)
            .map(|(id, s)| (id, s.model.clone().unwrap_or_else(|| json!({}))))
            .collect();
        if !models.is_empty() {
            message["metadata"] =
                json!({"a2uiClientDataModel":{"version":version,"surfaces":models}});
        }
    }
}
impl PanelHandle {
    pub fn tree(&self, surface: &str) -> Option<Node> {
        self.0.read().unwrap().surfaces.get(surface)?.root.clone()
    }
    pub fn theme(&self, surface: &str) -> Value {
        self.0
            .read()
            .unwrap()
            .surfaces
            .get(surface)
            .map(|s| s.theme.clone())
            .unwrap_or_else(|| json!({}))
    }
    pub fn surface_ids(&self) -> Vec<String> {
        self.0.read().unwrap().surfaces.keys().cloned().collect()
    }
    pub fn edit(&self, surface: &str, key: &str, value: Value) -> Result<(), String> {
        self.edit_target(surface, key, value, false)
    }
    /// Edit the mounted occurrence identified by Node::key. A stale key cannot resolve as a producer ID.
    pub fn edit_instance(&self, surface: &str, key: &str, value: Value) -> Result<(), String> {
        self.edit_target(surface, key, value, true)
    }
    fn edit_target(
        &self,
        surface: &str,
        key: &str,
        value: Value,
        instance_only: bool,
    ) -> Result<(), String> {
        let mut state = self.0.write().unwrap();
        let s = state.surfaces.get(surface).ok_or("unknown surface")?;
        let (key, binding) = s
            .find(key, instance_only)
            .ok_or("unknown or ambiguous component instance")?;
        let Interaction::Input {
            kind,
            path,
            id,
            props,
        } = binding
        else {
            return Err("component is not editable".into());
        };
        inputs::validate(kind, props, &value)?;
        let mut snapshot = s.snapshot.clone();
        let mut local = s.local.clone();
        if let Some(path) = path {
            let message = json!({"version":s.version,"updateDataModel":{"surfaceId":surface,"path":path,"value":value}});
            data_path::validate(&message).map_err(|e| e.to_string())?;
            snapshot.apply(&message).map_err(|e| e.to_string())?;
        } else {
            local.insert(key.to_owned(), (id.clone(), value));
        }
        let updated = Surface::compile(snapshot, s.generation, local, &state.settings)?;
        state.surfaces.insert(surface.into(), updated);
        Ok(())
    }
    pub fn can_activate(&self, surface: &str, key: &str) -> bool {
        let state = self.0.read().unwrap();
        matches!(
            state.surfaces.get(surface).and_then(|s| s.find(key, false)),
            Some((_, Interaction::Event { .. } | Interaction::Local { .. }))
        )
    }
    pub fn action(&self, surface: &str, key: &str) -> Option<Value> {
        self.activate(surface, key).ok().flatten()
    }
    pub fn activate(&self, surface: &str, key: &str) -> Result<Option<Value>, String> {
        self.activate_target(surface, key, false)
    }
    /// Activate the mounted occurrence identified by Node::key. A stale key cannot resolve as a producer ID.
    pub fn activate_instance(&self, surface: &str, key: &str) -> Result<Option<Value>, String> {
        self.activate_target(surface, key, true)
    }
    fn activate_target(
        &self,
        surface: &str,
        key: &str,
        instance_only: bool,
    ) -> Result<Option<Value>, String> {
        let state = self.0.read().unwrap();
        let s = state.surfaces.get(surface).ok_or("unknown surface")?;
        let (_, interaction) = s
            .find(key, instance_only)
            .ok_or("button unavailable or instance ambiguous")?;
        match interaction {
            Interaction::Event { id, name, context } => {
                let mut message = json!({"version":s.version,"action":{"surfaceId":surface,"sourceComponentId":id,"name":name,"context":context,
                    "timestamp":Utc::now().to_rfc3339_opts(SecondsFormat::Millis,true)}});
                state.attach_models(&mut message, &s.version);
                Ok(Some(message))
            }
            Interaction::Local { url, .. } => {
                let url = url.clone();
                drop(state);
                if let Some(url) = url {
                    open::that_detached(url).map_err(|e| e.to_string())?;
                }
                Ok(None)
            }
            _ => Err("component has no action".into()),
        }
    }
    pub fn client_error(&self, surface: &str, code: &str, path: &str, message: &str) -> Value {
        let state = self.0.read().unwrap();
        let version = state
            .surfaces
            .get(surface)
            .map_or("v0.9.1", |s| s.version.as_str());
        let mut e = Self::error(surface, code, message);
        e["version"] = json!(version);
        if code == "VALIDATION_FAILED" {
            e["error"]["path"] = json!(path);
        }
        state.attach_models(&mut e, version);
        e
    }
    pub fn error(surface: &str, code: &str, message: &str) -> Value {
        let mut error =
            json!({"version":"v0.9.1","error":{"code":code,"surfaceId":surface,"message":message}});
        if code == "VALIDATION_FAILED" {
            error["error"]["path"] = json!("");
        }
        error
    }
}
