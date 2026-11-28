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

impl Session {
    pub fn open(path: &Path) -> Result<(Self, Vec<Value>)> {
        let engine = Engine::default();
        let component = Component::from_file(&engine, path)?;
        let mut linker = Linker::new(&engine);
        wasmtime_wasi::p2::add_to_linker_sync(&mut linker)?;
        let mut store = Store::new(
            &engine,
            State {
                wasi: WasiCtx::builder().build(),
                table: ResourceTable::new(),
            },
        );
        let app = Application::instantiate(&mut store, &component, &linker)?;
        let initial = messages(app.call_initialize(&mut store)?)?;
        Ok((Self { store, app }, initial))
    }

    pub fn action(&mut self, action: &Value) -> Result<Vec<Value>> {
        messages(self.app.call_action(&mut self.store, &action.to_string())?)
    }
}
