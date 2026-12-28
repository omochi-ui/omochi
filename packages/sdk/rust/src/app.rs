#[cfg(feature = "runtime")]
use crate::resources::{ResourceRegistry, hello};
use std::{
    collections::{HashMap, HashSet},
    future::Future,
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use serde::de::DeserializeOwned;
use serde_json::{Map, Value};
use tokio::sync::{Mutex, mpsc, oneshot};
#[cfg(feature = "runtime")]
use tokio::task::JoinSet;

use crate::{ActionHandle, Declaration, Error, Reconciler, Result, STANDARD_CATALOG, Ui};

#[cfg(feature = "runtime")]
use crate::{StdioTransport, Transport};

type ActionFuture = Pin<Box<dyn Future<Output = Result<()>> + Send + 'static>>;
type View<S> = Arc<dyn Fn(&mut Ui, &S) -> Result<()> + Send + Sync>;
// Decode before constructing the handler future so the receive loop can isolate
// invalid client input without swallowing a handler's own Protocol errors.
type RegisteredAction<S> =
    Arc<dyn Fn(Value, ActionContext<S>) -> Result<ActionFuture> + Send + Sync>;

pub struct ActionContext<S> {
    state: Arc<Mutex<S>>,
    updates: mpsc::Sender<oneshot::Sender<Result<()>>>,
    update_lock: Arc<Mutex<()>>,
    revision: Arc<AtomicU64>,
}
impl<S> Clone for ActionContext<S> {
    fn clone(&self) -> Self {
        Self {
            state: self.state.clone(),
            updates: self.updates.clone(),
            update_lock: self.update_lock.clone(),
            revision: self.revision.clone(),
        }
    }
}
impl<S> ActionContext<S> {
    pub async fn update<F>(&self, mutator: F) -> Result<()>
    where
        F: FnOnce(&mut S),
    {
        // Keep each mutation and its publication together, including cloned contexts.
        let _update = self.update_lock.lock().await;
        // Reserve before mutating so completion can close admission while still
        // waiting for an accepted mutation to release the state lock and publish.
        let publication = self
            .updates
            .reserve()
            .await
            .map_err(|_| Error::Declaration("action has already completed".into()))?;
        {
            let mut state = self.state.lock().await;
            mutator(&mut state);
            self.revision.fetch_add(1, Ordering::AcqRel);
        }
        // Rendering must run with the state lock released. Runtime owns the transport.
        let (done, completed) = oneshot::channel();
        publication.send(done);
        completed
            .await
            .map_err(|_| Error::Declaration("action has already completed".into()))?
    }
}

pub struct App<S> {
    #[cfg(feature = "runtime")]
    pub resources: ResourceRegistry,
    catalog_id: String,
    version: crate::WireVersion,
    state: Arc<Mutex<S>>,
    views: HashMap<String, View<S>>,
    surface_order: Vec<String>,
    actions: HashMap<String, RegisteredAction<S>>,
}
impl<S: Send + Sync + 'static> App<S> {
    pub fn new(state: S) -> Self {
        Self::with_catalog(state, STANDARD_CATALOG)
    }
    pub fn with_catalog(state: S, catalog_id: impl Into<String>) -> Self {
        Self {
            #[cfg(feature = "runtime")]
            resources: ResourceRegistry::default(),
            catalog_id: catalog_id.into(),
            version: crate::WireVersion::default(),
            state: Arc::new(Mutex::new(state)),
            views: HashMap::new(),
            surface_order: vec![],
            actions: HashMap::new(),
        }
    }
    pub fn with_version(mut self, version: crate::WireVersion) -> Self {
        self.version = version;
        self
    }
    pub fn surface<F>(&mut self, surface_id: impl Into<String>, view: F) -> Result<&mut Self>
    where
        F: Fn(&mut Ui, &S) -> Result<()> + Send + Sync + 'static,
    {
        let surface_id = surface_id.into();
        crate::ir::validate_declaration_surface_id(&surface_id)?;
        if self.views.contains_key(&surface_id) {
            return Err(Error::Declaration(format!(
                "surface already registered: {surface_id:?}"
            )));
        }
        self.surface_order.push(surface_id.clone());
        self.views.insert(surface_id, Arc::new(view));
        Ok(self)
    }
    pub fn action<I, F, Fut>(
        &mut self,
        name: impl Into<String>,
        action: F,
    ) -> Result<ActionHandle<I>>
    where
        I: DeserializeOwned + Send + 'static,
        F: Fn(I, ActionContext<S>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<()>> + Send + 'static,
    {
        let name = name.into();
        if self.actions.contains_key(&name) {
            return Err(Error::Declaration(format!(
                "action already registered: {name:?}"
            )));
        }
        self.actions.insert(
            name.clone(),
            Arc::new(move |input, context| {
                let parsed = serde_json::from_value(input)
                    .map_err(|error| Error::Protocol(format!("invalid action input: {error}")))?;
                Ok(Box::pin(action(parsed, context)))
            }),
        );
        Ok(ActionHandle(name, std::marker::PhantomData))
    }
    pub fn build(self) -> Runtime<S> {
        Runtime::new(self)
    }
    #[cfg(feature = "runtime")]
    pub async fn start(self) -> Result<()> {
        self.build().start().await
    }
    #[cfg(feature = "runtime")]
    pub async fn start_with<T: Transport + 'static>(self, transport: T) -> Result<()> {
        self.build().start_with(transport).await
    }
}

pub struct Runtime<S> {
    #[cfg(feature = "runtime")]
    pub resources: ResourceRegistry,
    catalog_id: String,
    version: crate::WireVersion,
    state: Arc<Mutex<S>>,
    views: HashMap<String, View<S>>,
    surface_order: Vec<String>,
    actions: HashMap<String, RegisteredAction<S>>,
    reconciler: Reconciler,
    // A2UI retains sent definitions until the entire surface is deleted.
    published: HashMap<String, HashSet<String>>,
    #[cfg(feature = "runtime")]
    transport: Option<Box<dyn Transport>>,
    revision: Arc<AtomicU64>,
    #[cfg(feature = "runtime")]
    started: bool,
    ready: bool,
    closed: bool,
    #[cfg(feature = "runtime")]
    tasks: JoinSet<Result<()>>,
}
impl<S: Send + Sync + 'static> Runtime<S> {
    fn new(app: App<S>) -> Self {
        Self {
            #[cfg(feature = "runtime")]
            resources: app.resources,
            catalog_id: app.catalog_id,
            version: app.version,
            state: app.state,
            views: app.views,
            surface_order: app.surface_order,
            actions: app.actions,
            reconciler: Reconciler::with_version([], app.version),
            published: HashMap::new(),
            #[cfg(feature = "runtime")]
            transport: None,
            revision: Arc::new(AtomicU64::new(0)),
            #[cfg(feature = "runtime")]
            started: false,
            ready: false,
            closed: false,
            #[cfg(feature = "runtime")]
            tasks: JoinSet::new(),
        }
    }
    pub fn app_revision(&self) -> u64 {
        self.revision.load(Ordering::Acquire)
    }
    pub async fn read<R, F>(&self, reader: F) -> R
    where
        F: FnOnce(&S) -> R,
    {
        let state = self.state.lock().await;
        reader(&state)
    }
    pub fn ready(&self) -> bool {
        self.ready
    }
    pub fn is_closed(&self) -> bool {
        self.closed
    }
    #[cfg(feature = "runtime")]
    pub fn spawn<F>(&mut self, task: F)
    where
        F: Future<Output = Result<()>> + Send + 'static,
    {
        self.tasks.spawn(task);
    }
    #[cfg(feature = "runtime")]
    pub async fn shutdown(&mut self) {
        self.tasks.abort_all();
        while self.tasks.join_next().await.is_some() {}
        if let Some(transport) = &mut self.transport {
            transport.stop_receiving().await;
        }
        self.resources.close();
        self.closed = true;
    }
    pub async fn declaration(&self, surface_id: &str) -> Result<Declaration> {
        Ok(self.build_ui(surface_id).await?.build())
    }

    async fn build_ui(&self, surface_id: &str) -> Result<Ui> {
        let view = self
            .views
            .get(surface_id)
            .ok_or_else(|| Error::Declaration(format!("unknown surface: {surface_id:?}")))?;
        let state = self.state.lock().await;
        let mut ui = Ui::new(surface_id, &self.catalog_id);
        view(&mut ui, &state)?;
        Ok(ui)
    }
    pub async fn render(&mut self, surface_id: &str) -> Result<Vec<Value>> {
        self.build_ui(surface_id)
            .await?
            .render(&mut self.reconciler)
    }
    pub async fn surface(&self, surface_id: &str) -> Result<Vec<Value>> {
        let mut reconciler = self.reconciler.fresh();
        self.build_ui(surface_id).await?.render(&mut reconciler)
    }
    async fn render_all_and_send(&mut self) -> Result<Vec<Value>> {
        let mut all = vec![];
        for surface_id in self.surface_order.clone() {
            let messages = self.render(&surface_id).await?;
            #[cfg(feature = "runtime")]
            if let Some(transport) = &mut self.transport {
                for message in &messages {
                    transport.send(message).await?;
                    if message["version"] != "1.0" {
                        continue;
                    }
                    if message.get("createSurface").is_some() {
                        self.published.insert(surface_id.clone(), HashSet::new());
                    }
                    if message.get("deleteSurface").is_some() {
                        self.published.remove(&surface_id);
                    }
                    if let Some(nodes) = message
                        .pointer("/updateComponents/components")
                        .and_then(Value::as_array)
                    {
                        self.published
                            .entry(surface_id.clone())
                            .or_default()
                            .extend(
                                nodes
                                    .iter()
                                    .filter_map(|node| node["id"].as_str().map(str::to_owned)),
                            );
                    }
                }
            }
            all.extend(messages);
        }
        Ok(all)
    }
    pub async fn update<F>(&mut self, mutator: F) -> Result<Vec<Value>>
    where
        F: FnOnce(&mut S),
    {
        {
            let mut state = self.state.lock().await;
            mutator(&mut state);
        }
        self.revision.fetch_add(1, Ordering::AcqRel);
        self.render_all_and_send().await
    }
    pub async fn invoke(&mut self, name: &str, input: Value) -> Result<Vec<Value>> {
        self.invoke_checked(name, input, false).await
    }
    async fn invoke_checked(
        &mut self,
        name: &str,
        input: Value,
        skip_invalid_input: bool,
    ) -> Result<Vec<Value>> {
        let action = self
            .actions
            .get(name)
            .cloned()
            .ok_or_else(|| Error::Protocol(format!("unknown action: {name:?}")))?;
        let (updates, mut requests) = mpsc::channel(1);
        let prepared = action(
            input,
            ActionContext {
                state: self.state.clone(),
                updates,
                update_lock: Arc::new(Mutex::new(())),
                revision: self.revision.clone(),
            },
        );
        let mut running = match prepared {
            Ok(running) => running,
            Err(_) if skip_invalid_input => return Ok(Vec::new()),
            Err(error) => return Err(error),
        };
        let mut messages = Vec::new();
        let mut receiving = true;
        loop {
            tokio::select! {
                result = &mut running => {
                    // Reject late updates, but let reserved mutations finish and
                    // publish even when the handler returned an error.
                    requests.close();
                    while let Some(done) = requests.recv().await {
                        let result = self.render_all_and_send().await.map(|batch| messages.extend(batch));
                        let _ = done.send(result);
                    }
                    result?;
                    return Ok(messages);
                }
                request = requests.recv(), if receiving => {
                    let Some(done) = request else {
                        receiving = false;
                        continue;
                    };
                    let result = self.render_all_and_send().await.map(|batch| messages.extend(batch));
                    // Returning failures through update() lets the action handle them.
                    let _ = done.send(result);
                }
            }
        }
    }
    pub async fn handle(&mut self, message: Value) -> Result<Vec<Value>> {
        self.handle_checked(message, false).await
    }
    async fn handle_checked(
        &mut self,
        message: Value,
        skip_invalid_input: bool,
    ) -> Result<Vec<Value>> {
        let object = message
            .as_object()
            .ok_or_else(|| Error::Protocol("message must be an object".into()))?;
        if let Some(version) = object.get("version") {
            if version != self.version.as_str() {
                return Err(Error::Protocol("A2UI version mismatch".into()));
            }
            if self.version == crate::WireVersion::V1 {
                crate::snapshot::validate_client(
                    object,
                    |id| self.views.contains_key(id),
                    if self.catalog_id == STANDARD_CATALOG {
                        crate::v1::BASIC_V1
                    } else {
                        &self.catalog_id
                    },
                )?;
                if object.contains_key("error") {
                    return Ok(vec![]);
                }
            }
        }
        if object.get("type").and_then(Value::as_str) == Some("getSurface") {
            return self
                .surface(string_field(object, "surface")?.as_str())
                .await;
        }
        if object.get("type").and_then(Value::as_str) == Some("invoke") {
            let name = string_field(object, "action")?;
            return self
                .invoke_checked(
                    &name,
                    object.get("input").cloned().unwrap_or(Value::Null),
                    skip_invalid_input,
                )
                .await;
        }
        if let Some(error) = object.get("error") {
            let valid = object.get("version").and_then(Value::as_str) == Some("v0.9")
                && !object.contains_key("action")
                && error.as_object().is_some_and(|error| {
                    error.contains_key("code")
                        && error.get("surfaceId").is_some_and(Value::is_string)
                        && error.get("message").is_some_and(Value::is_string)
                        && (error.get("code").and_then(Value::as_str) != Some("VALIDATION_FAILED")
                            || (error.len() == 4
                                && error.get("path").is_some_and(Value::is_string)))
                });
            if !valid {
                return Err(Error::Protocol("invalid client error report".into()));
            }
            // Client reports describe renderer failures; they do not invoke an action.
            return Ok(Vec::new());
        }
        let payload = object
            .get("action")
            .and_then(Value::as_object)
            .filter(|v| {
                object.contains_key("version")
                    && v.get("surfaceId")
                        .and_then(Value::as_str)
                        .is_some_and(|id| self.views.contains_key(id))
            })
            .ok_or_else(|| Error::Protocol("invalid action surface or version".into()))?;
        let name = string_field(payload, "name")?;
        if self.version == crate::WireVersion::V1 {
            let id = string_field(payload, "surfaceId")?;
            let source = string_field(payload, "sourceComponentId")?;
            let exists = match self.reconciler.matches_action(&id, &source, &name) {
                Some(exists) => exists,
                None => {
                    // Inspect unrendered views without consuming the first render's initial diff.
                    let mut preview = self.reconciler.fresh();
                    self.build_ui(&id).await?.render(&mut preview)?;
                    preview.matches_action(&id, &source, &name) == Some(true)
                }
            };
            if !exists {
                if skip_invalid_input
                    && self
                        .published
                        .get(&id)
                        .is_some_and(|ids| ids.contains(&source))
                {
                    return Ok(Vec::new());
                }
                return Err(Error::Protocol("unknown action source".into()));
            }
        }
        let input = payload
            .get("context")
            .and_then(Value::as_object)
            .and_then(|value| value.get("input"))
            .or_else(|| payload.get("input"))
            .cloned()
            .unwrap_or(Value::Null);
        self.invoke_checked(&name, input, skip_invalid_input).await
    }
    pub async fn dispatch(&mut self, message: Value) -> Result<Vec<Value>> {
        self.handle(message).await
    }
    #[cfg(feature = "runtime")]
    pub async fn start_with<T: Transport + 'static>(&mut self, mut transport: T) -> Result<()> {
        if self.started {
            return Err(Error::Declaration(
                "runtime has already been started".into(),
            ));
        }
        if self.closed {
            return Err(Error::Declaration(
                "runtime has already been shut down".into(),
            ));
        }
        self.started = true;
        self.reconciler = Reconciler::with_version(transport.capabilities(), self.version);
        transport.set_resources(self.resources.clone());
        self.transport = Some(Box::new(transport));
        let result = async {
            self.transport.as_mut().unwrap().send(&hello()).await?;
            self.render_all_and_send().await?;
            self.ready = true;
            loop {
                let message = match self.transport.as_mut().unwrap().receive().await? {
                    Some(value) => value,
                    None => break,
                };
                let observe = message.get("type").and_then(Value::as_str) == Some("getSurface");
                let responses = self.handle_checked(message, true).await?;
                if observe {
                    if let Some(transport) = &mut self.transport {
                        for response in &responses {
                            transport.send(response).await?;
                        }
                    }
                }
            }
            Ok(())
        }
        .await;
        self.shutdown().await;
        result
    }
    #[cfg(feature = "runtime")]
    pub async fn start(&mut self) -> Result<()> {
        self.start_with(StdioTransport::new()).await
    }
}
fn string_field(object: &Map<String, Value>, name: &str) -> Result<String> {
    object
        .get(name)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| Error::Protocol(format!("message must contain string {name}")))
}
