//! A native host for the versioned omochi:app component contract.
use anyhow::{Result, anyhow};
use serde_json::Value;
use std::path::Path;
use wasmtime::{
    Engine, Store,
    component::{Component, Linker, ResourceTable},
};
use wasmtime_wasi::{WasiCtx, WasiCtxView, WasiView};

wasmtime::component::bindgen!({
    path: "../../../spec/wit",
    world: "application",
});

struct State {
    wasi: WasiCtx,
    table: ResourceTable,
}

impl WasiView for State {
    fn ctx(&mut self) -> WasiCtxView<'_> {
        WasiCtxView {
            ctx: &mut self.wasi,
            table: &mut self.table,
        }
    }
}

pub struct Session {
    store: Store<State>,
    app: Application,
}

fn messages(batch: Result<Vec<String>, String>) -> Result<Vec<Value>> {
    batch
        .map_err(|e| anyhow!(e))?
        .into_iter()
        .map(|json| Ok(serde_json::from_str(&json)?))
        .collect()
}

fn prepare(engine: &Engine, component: &Component) -> Result<ApplicationPre<State>> {
    let mut linker = Linker::new(engine);
    wasmtime_wasi::p2::add_to_linker_sync(&mut linker)?;
    Ok(ApplicationPre::new(linker.instantiate_pre(component)?)?)
}

/// Check the host's WASI imports and generated WIT export types without running the guest.
pub fn validate_component(bytes: &[u8]) -> Result<()> {
    let engine = Engine::default();
    let component = Component::from_binary(&engine, bytes)?;
    prepare(&engine, &component)?;
    Ok(())
}

impl Session {
    pub fn open(path: &Path) -> Result<(Self, Vec<Value>)> {
        let engine = Engine::default();
        let component = Component::from_file(&engine, path)?;
        let prepared = prepare(&engine, &component)?;
        let mut store = Store::new(
            &engine,
            State {
                wasi: WasiCtx::builder().build(),
                table: ResourceTable::new(),
            },
        );
        let app = prepared.instantiate(&mut store)?;
        let initial = messages(app.call_initialize(&mut store)?)?;
        Ok((Self { store, app }, initial))
    }

    pub fn action(&mut self, action: &Value) -> Result<Vec<Value>> {
        messages(self.app.call_action(&mut self.store, &action.to_string())?)
    }
}
