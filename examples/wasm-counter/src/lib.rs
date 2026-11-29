use futures::executor::block_on;
use omochi_ui::{App, Runtime};
use serde_json::Value;
use std::cell::RefCell;

wit_bindgen::generate!({ path: "../../spec/wit", world: "application" });

struct Counter;
export!(Counter);

thread_local! {
    static RUNTIME: RefCell<Option<Runtime<u32>>> = const { RefCell::new(None) };
}

fn counter() -> omochi_ui::Result<Runtime<u32>> {
    let mut app = App::new(0);
    let increment = app.action::<(), _, _>("increment", |_, ctx| async move {
        ctx.update(|n| *n += 1).await
    })?;
    app.surface("main", move |ui, count| {
        ui.column(Default::default(), |ui| {
            ui.text(count.to_string())?;
            ui.button("Increment", increment.call(())?, Default::default())
        })
    })?;
    Ok(app.build())
}

fn encode(messages: omochi_ui::Result<Vec<Value>>) -> Result<Vec<String>, String> {
    Ok(messages
        .map_err(|e| e.to_string())?
        .into_iter()
        .map(|m| m.to_string())
        .collect())
}

impl Guest for Counter {
    fn initialize() -> Result<Vec<String>, String> {
        RUNTIME.with_borrow_mut(|slot| {
            if slot.is_some() {
                return Err("already initialized".into());
            }
            let mut runtime = counter().map_err(|e| e.to_string())?;
            let messages = encode(block_on(runtime.render("main")))?;
            *slot = Some(runtime);
            Ok(messages)
        })
    }

    fn action(message: String) -> Result<Vec<String>, String> {
        RUNTIME.with_borrow_mut(|slot| {
            let runtime = slot.as_mut().ok_or("not initialized")?;
            let action = serde_json::from_str(&message).map_err(|e| e.to_string())?;
            encode(block_on(runtime.handle(action)))
        })
    }
}
