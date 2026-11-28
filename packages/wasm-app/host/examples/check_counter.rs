//! Exercise the guest through WIT with no window, UI framework or native IPC.
use anyhow::{Context, Result, ensure};
use omochi_app_host::Session;
use serde_json::{Value, json};
use std::{env, path::PathBuf};

fn components(batch: &[Value]) -> impl Iterator<Item = &Value> {
    batch
        .iter()
        .filter(|m| m["updateComponents"]["surfaceId"] == "main")
        .filter_map(|m| m["updateComponents"]["components"].as_array())
        .flatten()
}

fn main() -> Result<()> {
    let path = PathBuf::from(
        env::args_os()
            .nth(1)
            .context("expected path to counter.wasm")?,
    );
    let (mut session, initial) = Session::open(&path)?;
    ensure!(initial.iter().all(|m| m["version"] == "v0.9"));
    ensure!(
        components(&initial).any(|c| c["text"] == "0"),
        "missing initial count"
    );
    let button = components(&initial)
        .find(|c| c["component"] == "Button")
        .context("missing button")?;
    let event = &button["action"]["event"];
    let update = session.action(&json!({
        "version": "v0.9",
        "action": {
            "surfaceId": "main", "sourceComponentId": button["id"],
            "name": event["name"], "context": event["context"],
            "timestamp": "2026-01-01T00:00:00Z"
        }
    }))?;
    ensure!(
        components(&update).any(|c| c["text"] == "1"),
        "missing updated count"
    );
    println!("WIT counter: 0 -> 1 after one Action from {}", button["id"]);
    Ok(())
}
