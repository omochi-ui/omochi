//! Transport-independent A2UI 1.0 Basic Catalog client.
mod datetime;
mod drafts;
mod expressions;
mod inputs;
pub use datetime::{
    bounded_datetime, calendar_bound_day, datetime_editor, exceeded_datetime_limit, input_clock,
    parse_input_datetime, parse_zoned_datetime, split_input_datetime,
};
pub use inputs::{current_choices, number_input_text, slider_position, slider_value};
mod intl;
mod schema;
mod text;
mod tree;
pub use text::{TextRun, TextStyle, component_text_runs, text_runs};

use chrono::{SecondsFormat, Utc};
use indexmap::IndexMap;
use omochi_ui::data_path;
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, HashMap},
    ops::Deref,
    sync::{Arc, RwLock},
};
use tree::{Interaction, Surface};
pub use tree::{Node, Notice};
use url::Url;

pub const BASIC_CATALOG: &str = "https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json";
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
        self.apply_message(message, &mut String::new())
    }
    fn apply_message(&mut self, message: &Value, error_path: &mut String) -> Result<(), String> {
        if message["version"] != "1.0" {
            *error_path = "/version".into();
            return Err("expected A2UI 1.0".into());
        }
        let kinds: [(&str, &[&str]); 4] = [
            (
                "createSurface",
                &[
                    "surfaceId",
                    "catalogId",
                    "metadata",
                    "sendDataModel",
                    "components",
                    "dataModel",
                ],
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
                return Err("expected 1.0 Basic Catalog".into());
            }
            if let Some(theme) = body.pointer("/metadata/extensions/omochiTheme") {
                validate_theme(theme)?;
            }
            if object.get("sendDataModel").is_some_and(|v| !v.is_boolean()) {
                return Err("expected boolean sendDataModel".into());
            }
        }

        let existing = state.surfaces.get(id);
        data_path::validate(message).map_err(|e| e.to_string())?;
        let snapshot = if kind == "updateComponents" {
            let batch = body["components"]
                .as_array()
                .ok_or("expected component array")?;
            if batch.is_empty() {
                return Err("expected at least one component".into());
            }
            let surface = existing.ok_or_else(|| format!("unknown surface: {id:?}"))?;
            surface
                .snapshot
                .with_validated_components(id, batch, |i, component| {
                    schema::validate(component).map_err(|(field, message)| {
                        *error_path = format!("/components/{i}{field}");
                        format!(
                            "component {}{field}: {message}",
                            component["id"].as_str().unwrap_or("?")
                        )
                    })
                })
                .map_err(|e| e.to_string())?
        } else {
            if let Some(batch) = body["components"].as_array() {
                for (i, component) in batch.iter().enumerate() {
                    schema::validate(component).map_err(|(field, message)| {
                        *error_path = format!("/components/{i}{field}");
                        message
                    })?;
                }
            }
            let mut snapshot = existing
                .map(|s| s.snapshot.as_ref().clone())
                .unwrap_or_default();
            snapshot.apply(message).map_err(|e| e.to_string())?;
            snapshot
        };
        let mut local = existing.map(|s| s.local.clone()).unwrap_or_default();
        if let Some(batch) = body["components"].as_array() {
            local.retain(|_, edit| {
                !batch
                    .iter()
                    .any(|wire| wire["id"].as_str() == Some(&edit.component))
            });
        }
        let (mut drafts, invalidation, mut changed_identity) = match existing {
            Some(s) if kind == "updateDataModel" => {
                let empty = json!({});
                let confirmed = s.snapshot.data_model(id).unwrap_or(&empty);
                let (candidate, reset) = s.drafts.server(
                    confirmed,
                    snapshot.data_model(id).unwrap_or(&empty),
                    body,
                    &s.displayed_owners(),
                    s.local_ownerships(),
                )?;
                let changed = reset.revokes_identity;
                (candidate, reset, changed)
            }
            Some(s) => (s.drafts.clone(), drafts::Invalidation::default(), false),
            None => Default::default(),
        };
        let mut reset = invalidation.paths;
        let mut view_records = invalidation.view_records;
        let rebound = body["components"]
            .as_array()
            .is_some_and(|batch| drafts.discard_rebound_templates(batch, &mut reset));
        if let Some(old) = existing
            && rebound
        {
            view_records.extend(drafts.settle_owners(
                snapshot.data_model(id).unwrap_or(&Value::Null),
                old.snapshot.data_model(id).unwrap_or(&Value::Null),
                &old.drafts,
                None,
                &mut reset,
                &old.displayed_owners(),
            )?);
        }
        let removed = invalidation.removed_map_key.as_deref();
        let is_removed = |path: &str| removed.is_some_and(|row| drafts::covers(row, path));
        let mut callback_reset: BTreeSet<_> = reset
            .iter()
            .chain(&invalidation.local_rows)
            .filter(|path| !is_removed(path))
            .cloned()
            .collect();
        if let Some(old) = existing {
            let unrelated = |key: &String| !old.input_scopes(key).any(is_removed);
            let previous = local.keys().filter(|key| unrelated(key)).count();
            let mut local_reset = invalidation.local_rows;
            local_reset.extend(reset.iter().cloned());
            old.retain_local(
                &mut local,
                &drafts,
                snapshot.data_model(id).unwrap_or(&json!({})),
                &local_reset,
                invalidation.record.as_ref(),
            );
            changed_identity |= previous != local.keys().filter(|key| unrelated(key)).count();
            callback_reset.extend(view_records.iter().cloned());
            reset.extend(view_records);
        }
        // The callback table gives deleted map owners their own revision.
        // Other ownership changes still invalidate the surface generation.
        let generation = existing
            .filter(|s| !rebound && !changed_identity && !s.revokes_callbacks(&callback_reset))
            .map_or(state.next_generation, |s| s.generation);
        if existing.is_none_or(|before| before.generation != generation) {
            drafts.forget_retired_map_rows();
        }
        // A retired map key can revoke just its dependent widgets without
        // changing the generation of unrelated callbacks. Seed a fresh view
        // generation before restoring the unaffected branches below.
        let view_generation = if removed.is_some() {
            state.next_generation
        } else {
            generation
        };
        let mut surface = Surface::compile(
            Arc::new(snapshot),
            drafts,
            generation,
            view_generation,
            local,
            &state.settings,
        )?;
        if let Some(old) = existing {
            let remount = kind == "updateComponents" && !surface.preserves_mounts(old);
            // A late data update may mount the first editor in a replacement
            // list. Reconcile it before publishing its tree and callbacks.
            let changed = (remount
                || (!surface.drafts.is_empty() && !old.preserves_mounts(&surface)))
                && surface.discard_replaced_scopes(old, id, &mut reset)?;
            if remount || changed {
                surface = Surface::compile(
                    surface.snapshot,
                    surface.drafts,
                    state.next_generation,
                    state.next_generation,
                    surface.local,
                    &state.settings,
                )?;
            }
            surface.inherit_views(old, &reset);
        }
        if surface.generation == state.next_generation || view_generation == state.next_generation {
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
        let mut path = String::new();
        self.apply_message(message, &mut path).map_err(|error| {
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
            self.client_error(surface, "VALIDATION_FAILED", &path, &error)
        })
    }
    pub fn handle(&self) -> PanelHandle {
        self.handle.clone()
    }
    /// Refresh the borrowed compatibility rows after an edit through a shared
    /// handle. Tree consumers can read the current hierarchy directly.
    pub fn refresh_items(&mut self, surface: &str) -> &[Item] {
        let mut items = Vec::new();
        if let Some(s) = self.handle.0.read().unwrap().surfaces.get(surface) {
            if let Some(root) = &s.root {
                root.items(&mut items);
            }
            self.items.insert(surface.into(), items);
        }
        self.items(surface)
    }

    pub fn items(&self, surface: &str) -> &[Item] {
        self.items
            .get(surface)
            .map(Vec::as_slice)
            .unwrap_or_default()
    }
    pub fn capabilities() -> Value {
        json!({"1.0":{"supportedCatalogIds":[BASIC]}})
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
                let mut next = Surface::compile(
                    s.snapshot.clone(),
                    s.drafts.clone(),
                    s.generation,
                    s.generation,
                    s.local.clone(),
                    &settings,
                )?;
                next.inherit_views(s, &BTreeSet::new());
                Ok((id.clone(), next))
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
        self.edit_target(surface, key, value, false).map(|_| ())
    }
    /// Edit the mounted occurrence identified by Node::key. A stale key cannot resolve as a producer ID.
    pub fn edit_instance(&self, surface: &str, key: &str, value: Value) -> Result<(), String> {
        self.edit_target(surface, key, value, true).map(|_| ())
    }
    /// After a successful edit, return the current key only if the same
    /// editor remains mounted. Hosts can receive more input before redraw.
    pub fn edit_and_rebind(
        &self,
        surface: &str,
        key: &str,
        value: Value,
    ) -> Result<Option<String>, String> {
        self.edit_target(surface, key, value, true)
    }
    fn edit_target(
        &self,
        surface: &str,
        key: &str,
        value: Value,
        instance_only: bool,
    ) -> Result<Option<String>, String> {
        let mut state = self.0.write().unwrap();
        let s = state.surfaces.get(surface).ok_or("unknown surface")?;
        let (key, binding) = s
            .find(key, instance_only)
            .ok_or("unknown or ambiguous component instance")?;
        let Interaction::Input {
            kind,
            scope,
            path,
            id,
            props,
        } = binding
        else {
            return Err("component is not editable".into());
        };
        let value = inputs::normalize(kind, props, value)?;
        let mut local = s.local.clone();
        let mut reset = BTreeSet::new();
        let mut generation = s.generation;
        let mut drafts = s.drafts.clone();
        let empty = json!({});
        let confirmed = s.snapshot.data_model(surface).unwrap_or(&empty);
        if let Some(path) = path {
            data_path::validate_resolved(path).map_err(|e| e.to_string())?;
            let revoke = s.revokes_row_callbacks(path, scope)
                || s.changes_identity(confirmed, path, &value)
                || (!value.is_null()
                    && drafts.recreates_named_row(path, |row| {
                        !s.mounted_rows().any(|mounted| mounted == row)
                    }));
            // Editing the current scalar row replaces its other drafts
            // and callbacks only when the value actually changes.
            let replaces_rows = revoke || path == scope;
            if replaces_rows {
                reset = drafts.discard_replaced_rows(confirmed, path, &value)?;
                if revoke || !reset.is_empty() {
                    generation = state.next_generation;
                }
            }
            let (edited, invalidation) =
                drafts.edit(confirmed, path, scope, s.input_templates(key), &value)?;
            drafts = edited;
            if !invalidation.paths.is_empty() {
                generation = state.next_generation;
                reset.extend(invalidation.paths);
            }
            let record = invalidation.record.as_ref();
            if replaces_rows || !reset.is_empty() || invalidation.recheck_projection {
                let views = drafts.settle_owners(
                    confirmed,
                    confirmed,
                    &s.drafts,
                    Some(path),
                    &mut reset,
                    &s.displayed_owners(),
                )?;

                if !views.is_empty() || s.revokes_callbacks(&reset) {
                    generation = state.next_generation;
                }
                s.retain_local(&mut local, &drafts, confirmed, &reset, record);
                reset.extend(views);
            }
        } else {
            local.insert(
                key.to_owned(),
                tree::LocalEdit {
                    component: id.clone(),
                    value,
                    ownership: drafts.ownership(
                        confirmed,
                        &drafts.compose(confirmed.clone())?,
                        s.input_scopes(key),
                    ),
                },
            );
        }
        if generation != s.generation {
            drafts.forget_retired_map_rows();
        }
        let mut updated = Surface::compile(
            s.snapshot.clone(),
            drafts,
            generation,
            generation,
            local,
            &state.settings,
        )?;
        updated.inherit_views(s, &reset);
        let callback = updated.retain_editor(s, key);
        if generation != s.generation {
            state.next_generation += 1;
        }
        state.surfaces.insert(surface.into(), updated);
        Ok(callback)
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
            Interaction::Event {
                id,
                name,
                context,
                user_message,
            } => {
                let mut message = json!({"version":s.version,"action":{"surfaceId":surface,"sourceComponentId":id,"name":name,"context":context,
                    "timestamp":Utc::now().to_rfc3339_opts(SecondsFormat::Millis,true)}});

                if let Some(text) = user_message {
                    message["action"]["userMessage"] = json!(text);
                }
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
            .map_or("1.0", |s| s.version.as_str());
        let mut e = Self::error(surface, code, message);
        e["version"] = json!(version);
        if matches!(
            code,
            "VALIDATION_FAILED" | "UNALLOWED_PARENT" | "UNALLOWED_CHILD"
        ) {
            e["error"]["path"] = json!(path);
        }

        e
    }
    pub fn error(surface: &str, code: &str, message: &str) -> Value {
        let mut error =
            json!({"version":"1.0","error":{"code":code,"surfaceId":surface,"message":message}});
        if matches!(
            code,
            "VALIDATION_FAILED" | "UNALLOWED_PARENT" | "UNALLOWED_CHILD"
        ) {
            error["error"]["path"] = json!("");
        }
        error
    }
}
