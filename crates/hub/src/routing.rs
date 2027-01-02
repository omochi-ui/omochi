use anyhow::{Context, Result, bail};
use omochi_protocol::session::{valid_node_id, valid_service_id};
use serde_json::Value;

pub fn split_route(route: &str) -> Result<(&str, &str)> {
    let (node, service) = route.split_once('~').context("missing node")?;
    if !valid_node_id(node) || !valid_service_id(service) {
        bail!("invalid route")
    }
    Ok((node, service))
}
pub fn prefix(route: &str, mut message: Value) -> Result<Value> {
    split_route(route)?;
    if !matches!(message["version"].as_str(), Some("1.0")) {
        bail!("unsupported A2UI version")
    }
    for key in [
        "createSurface",
        "updateComponents",
        "updateDataModel",
        "deleteSurface",
    ] {
        if let Some(body) = message.get_mut(key) {
            let id = body
                .get("surfaceId")
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty())
                .context("missing surface ID")?;
            body["surfaceId"] = format!("{route}/{id}").into();
            return Ok(message);
        }
    }
    bail!("invalid server message")
}
pub fn route_action(mut message: Value) -> Result<(String, Value)> {
    if !matches!(message["version"].as_str(), Some("1.0")) {
        bail!("unsupported A2UI version")
    }
    for key in ["action", "error"] {
        if let Some(body) = message.get_mut(key) {
            let id = body
                .get("surfaceId")
                .and_then(Value::as_str)
                .context("missing surface ID")?;
            let (route, surface) = id.split_once('/').context("missing route")?;
            split_route(route)?;
            if surface.is_empty() {
                bail!("empty surface")
            }
            let route = route.to_owned();
            body["surfaceId"] = surface.into();
            if message.get("metadata").is_some() {
                bail!("unexpected client metadata")
            }
            return Ok((route, message));
        }
    }
    bail!("invalid client message")
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn rejects_full_models_and_preserves_nested_surface_ids() {
        let route = format!("{}~app", "a".repeat(64));
        let other = format!("{}~other", "a".repeat(64));
        let input = json!({"version":"1.0","action":{"surfaceId":format!("{route}/nested/main"),"name":"click"},"metadata":{"a2uiClientDataModel":{"surfaces":{format!("{route}/nested/main"): {"draft":"mine"},format!("{other}/main"): {"secret":"other"}}}}});
        assert!(route_action(input.clone()).is_err());
        let mut clean = input;
        clean.as_object_mut().unwrap().remove("metadata");
        let (target, output) = route_action(clean).unwrap();
        assert_eq!(target, route);
        assert_eq!(output["action"]["surfaceId"], "nested/main");
        assert!(output.get("metadata").is_none());
    }
}

#[cfg(test)]
mod version_tests {
    use super::*;
    use omochi_ui::A2uiSnapshot;
    use serde_json::json;

    #[test]
    fn legacy_frames_are_rejected_without_disturbing_live_services() {
        let legacy = format!("{}~one", "a".repeat(64));
        let current = format!("{}~two", "a".repeat(64));
        for op in [
            "createSurface",
            "deleteSurface",
            "updateComponents",
            "updateDataModel",
        ] {
            assert!(prefix(&current, json!({"version":"1.0", op: {"surfaceId":""}})).is_err());
        }
        let mut state = A2uiSnapshot::new();
        let fixture: Value =
            serde_json::from_str(include_str!("../../../spec/fixtures/a2ui-v1/basic.json"))
                .unwrap();
        let mut actions: Vec<Value> =
            serde_json::from_str(include_str!("../../../spec/fixtures/a2ui-v1/actions.json"))
                .unwrap();
        assert!(
            prefix(
                &legacy,
                json!({"version":"v0.9","createSurface":{"surfaceId":"main","catalogId":"test"}})
            )
            .is_err()
        );
        for message in fixture["initialMessages"].as_array().unwrap() {
            state
                .apply(&prefix(&current, message.clone()).unwrap())
                .unwrap();
        }
        let mut action = actions.pop().unwrap();
        action["action"]["surfaceId"] = json!(format!("{current}/main"));
        let (route, local) = route_action(action).unwrap();
        assert_eq!(route, current);
        assert_eq!(local["action"]["surfaceId"], "main");
        state.check_client(&local, Some(&current)).unwrap();
        assert!(state.check_client(&local, Some(&legacy)).is_err());
        let mut wrong = local.clone();
        wrong["version"] = json!("v0.9");
        assert!(state.check_client(&wrong, Some(&current)).is_err());
        state
            .apply(
                &prefix(
                    &current,
                    json!({"version":"1.0","deleteSurface":{"surfaceId":"main"}}),
                )
                .unwrap(),
            )
            .unwrap();
        assert!(state.check_client(&local, Some(&current)).is_err());
        assert!(state.surface_ids().is_empty());
    }
}
