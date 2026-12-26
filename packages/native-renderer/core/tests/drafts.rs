use omochi_renderer_core::{BASIC_CATALOG, Panel};
use serde_json::{Value, json};

fn patch(path: &str, value: Value) -> Value {
    json!({"version":"1.0","updateDataModel":{"surfaceId":"main","path":path,"value":value}})
}

fn panel() -> Panel {
    let mut panel = Panel::default();
    panel.apply(&json!({"version":"1.0","createSurface":{
        "surfaceId":"main","catalogId":BASIC_CATALOG,
        "dataModel":{"items":[{"id":"A","choices":["a","b"]}]},
        "components":[
            {"component":"Column","id":"root","children":["picker","save"]},
            {"component":"ChoicePicker","id":"picker","label":"Items","variant":"multipleSelection",
             "options":[{"label":"A","value":"a"},{"label":"B","value":"b"},
                        {"label":"C","value":"c"},{"label":"D","value":"d"}],
             "value":{"@path":"/items/0/choices"}},
            {"component":"Button","id":"save","child":"label","action":{"event":{
                "name":"save","context":{"input":{"@path":"/items/0"}}}}},
            {"component":"Text","id":"label","text":"Save"}
        ]
    }})).unwrap();
    panel
}

fn check(panel: &Panel, id: &str, selection: Value) {
    let tree = panel.tree("main").unwrap();
    assert_eq!(tree.children[0].props["value"], selection);
    let action = panel
        .activate_instance("main", &tree.children[1].key)
        .unwrap()
        .unwrap();
    assert_eq!(
        action["action"]["context"]["input"],
        json!({"id":id,"choices":selection})
    );
}

#[test]
fn a_partial_confirmation_cannot_transfer_a_selection_to_the_next_owner() {
    let mut panel = panel();
    let tree = panel.tree("main").unwrap();
    let handle = panel.handle();
    let field = &tree.children[0].key;
    check(&panel, "A", json!(["a", "b"]));
    handle
        .edit_instance("main", field, json!(["a", "c"]))
        .unwrap();
    check(&panel, "A", json!(["a", "c"]));
    panel
        .apply(&patch("/items/0/choices/0", json!("d")))
        .unwrap();
    panel.set_locale("ja-JP").unwrap();
    panel.set_network_media(false).unwrap();
    check(&panel, "A", json!(["d", "c"]));
    assert!(
        panel
            .apply(&patch("/items/0/choices/0", Value::Null))
            .is_err()
    );
    let mounted = panel.tree("main").unwrap();
    let field = &mounted.children[0].key;
    assert!(
        handle
            .edit_instance("main", field, json!(["invalid"]))
            .is_err()
    );
    check(&panel, "A", json!(["d", "c"]));
    let current = panel.tree("main").unwrap();
    let field = &current.children[0].key;
    let button = &current.children[1].key;
    panel.apply(&patch("/items/0/id", json!("B"))).unwrap();
    check(&panel, "B", json!(["d", "b"]));
    assert!(handle.activate_instance("main", button).is_err());
    assert!(handle.edit_instance("main", field, json!(["a"])).is_err());
}

#[test]
fn identical_server_root_revokes_mounted_instances_and_discards_drafts() {
    let mut panel = panel();
    panel.edit("main", "picker", json!(["c"])).unwrap();
    let tree = panel.tree("main").unwrap();
    panel
        .apply(&patch(
            "/",
            json!({"items":[{"id":"A","choices":["a","b"]}]}),
        ))
        .unwrap();
    check(&panel, "A", json!(["a", "b"]));
    assert!(
        panel
            .activate_instance("main", &tree.children[1].key)
            .is_err()
    );
}

#[test]
fn replacing_scalar_rows_cannot_retarget_a_mounted_button() {
    let mut panel = Panel::default();
    panel
        .apply(&json!({"version":"1.0","createSurface":{
            "surfaceId":"main","catalogId":BASIC_CATALOG,"dataModel":{"items":["A"]},
            "components":[
                {"id":"root","component":"List","children":{"componentId":"save","path":"/items"}},
                {"component":"Button","id":"save","child":"label","action":{"event":{
                    "name":"save","context":{"input":{"@path":"."}}}}},
                {"component":"Text","id":"label","text":"Save"}
            ]
        }}))
        .unwrap();
    let tree = panel.tree("main").unwrap();
    let old = &tree.children[0].key;
    assert_eq!(
        panel.activate_instance("main", old).unwrap().unwrap()["action"]["context"]["input"],
        "A"
    );
    panel.apply(&patch("/items/0", json!("B"))).unwrap();
    assert!(panel.activate_instance("main", old).is_err());
    assert_eq!(
        panel.activate("main", "save").unwrap().unwrap()["action"]["context"]["input"],
        "B"
    );
}

#[test]
fn sdk_sparse_confirmation_uses_only_current_drafts() {
    let cases: Vec<Value> = serde_json::from_str(include_str!(
        "../../../../spec/fixtures/a2ui-v1/data-model.json"
    ))
    .unwrap();
    let case = cases
        .iter()
        .find(|c| {
            c["name"]
                == "submit a list with multiple gaps and confirm all rows except the first gap"
        })
        .unwrap();
    let mut panel = Panel::default();
    for message in case["initialMessages"].as_array().unwrap() {
        panel.apply(message).unwrap();
    }
    let tree = panel.tree("main").unwrap();
    panel
        .edit_instance("main", &tree.children[0].key, json!("Tea"))
        .unwrap();
    let updated = panel.tree("main").unwrap();
    let rows = &updated.children[2].children;
    assert_eq!(rows.len(), 4);
    panel
        .edit_instance("main", &rows[1].key, json!("Edited"))
        .unwrap();
    for message in case["messages"].as_array().unwrap() {
        panel.apply(message).unwrap();
    }
    let action = panel.activate("main", "root").unwrap().unwrap();
    assert_eq!(
        action["action"]["context"]["input"],
        case["expectedInputs"]["rows"]
    );
}

#[test]
fn removing_and_recreating_local_rows_revokes_previous_callbacks() {
    for nested in [false, true] {
        let (path, data, outer) = if nested {
            (
                ".",
                json!({"groups":[["A"]]}),
                json!({"componentId":"group","path":"/groups"}),
            )
        } else {
            ("/items", json!({"items":["A"]}), json!(["group"]))
        };
        let mut panel = Panel::default();
        panel
            .apply(&json!({"version":"1.0","createSurface":{
                "surfaceId":"main","catalogId":BASIC_CATALOG,"dataModel":data,
                "components":[
                    {"id":"root","component":"Column","children":outer},
                    {"id":"group","component":"Column","children":["pick","rows"]},
                    {"id":"pick","component":"ChoicePicker","label":"Pick","value":{"@path":path},
                     "options":[{"label":"A","value":"A"},{"label":"B","value":"B"}]},
                    {"id":"rows","component":"List","children":{"componentId":"save","path":path}},
                    {"component":"Button","id":"save","child":"label","action":{"event":{
                        "name":"save","context":{"input":{"@path":"."}}}}},
                    {"component":"Text","id":"label","text":{"@path":"."}}
                ]
            }}))
            .unwrap();
        let tree = panel.tree("main").unwrap();
        let old = &tree.children[0].children[1].children[0].key;
        assert!(panel.can_activate("main", old));
        panel.edit("main", "pick", json!([])).unwrap();
        panel.edit("main", "pick", json!(["B"])).unwrap();
        assert!(panel.activate_instance("main", old).is_err());
        assert_eq!(
            panel.activate("main", "save").unwrap().unwrap()["action"]["context"]["input"],
            "B"
        );
        assert!(
            matches!(panel.refresh_items("main"), [omochi_renderer_core::Item::Button { label, .. }] if label == "B")
        );
    }
}
#[test]
fn deleting_a_local_only_collection_also_discards_scoped_absolute_writes() {
    for path in ["/items", "/items/0/name"] {
        let mut panel = Panel::default();
        panel.apply(&json!({"version":"1.0","createSurface":{
        "surfaceId":"main","catalogId":BASIC_CATALOG,"dataModel":{"selection":"original"},
        "components":[
            {"id":"root","component":"Column","children":["name","rows","save"]},
            {"id":"name","component":"TextField","label":"Name","value":{"@path":"/items/0/name"}},
            {"id":"rows","component":"List","children":{"componentId":"select","path":"/items"}},
            {"id":"select","component":"TextField","label":"Selection","value":{"@path":"/selection"}},
            {"component":"Button","id":"save","child":"label","action":{"event":{
                "name":"save","context":{"input":{"@path":"/selection"}}}}},
            {"component":"Text","id":"label","text":"Save"}
        ]
    }})).unwrap();
        panel.edit("main", "name", json!("A")).unwrap();
        panel.edit("main", "select", json!("for A")).unwrap();
        let tree = panel.tree("main").unwrap();
        let key = &tree.children[1].children[0].key;
        assert!(panel.apply(&patch("/items/0", Value::Null)).is_err());
        panel.apply(&patch(path, Value::Null)).unwrap();
        panel.apply(&patch("/items/0/name", json!("B"))).unwrap();
        assert!(panel.edit_instance("main", key, json!("stale")).is_err());
        assert_eq!(
            panel.activate("main", "save").unwrap().unwrap()["action"]["context"]["input"],
            "original"
        );
    }
}
