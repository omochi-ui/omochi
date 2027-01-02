use omochi_renderer_core::{BASIC_CATALOG, Node, Panel};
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
fn a_choice_edit_can_recover_multiple_duplicates_in_order() {
    let mut panel = panel();
    panel
        .apply(&patch("/items/0/choices", json!(["b", "b", "a", "a"])))
        .unwrap();
    assert!(!panel.can_activate("main", "save"));
    let props = &panel.tree("main").unwrap().children[0].props;
    let mut choices = omochi_renderer_core::current_choices(props);
    choices.push(json!("c"));
    panel.edit("main", "picker", Value::Array(choices)).unwrap();
    check(&panel, "A", json!(["b", "a", "c"]));
}

#[test]
fn a_hidden_picker_still_checks_pending_edits_to_other_elements() {
    let mut panel = panel();
    let show = |children: Value| {
        json!({"version":"1.0","updateComponents":{"surfaceId":"main","components":[
            {"id":"root","component":"Column","children":children},
            {"id":"first","component":"TextField","label":"First","value":{"@path":"/items/0/choices/0"}},
            {"id":"second","component":"TextField","label":"Second","value":{"@path":"/items/0/choices/1"}}
        ]}})
    };
    panel
        .apply(&show(json!(["picker", "first", "second", "save"])))
        .unwrap();
    panel.edit("main", "second", json!("a")).unwrap();
    assert!(!panel.can_activate("main", "save"));
    panel.edit("main", "second", json!("c")).unwrap();
    assert!(panel.can_activate("main", "save"));
    panel
        .apply(&show(json!(["first", "second", "save"])))
        .unwrap();
    panel.edit("main", "second", json!("a")).unwrap();
    assert!(!panel.can_activate("main", "save"));
    panel.edit("main", "first", json!("x")).unwrap();
    assert!(!panel.can_activate("main", "save"));
    panel.edit("main", "second", json!("c")).unwrap();
    assert!(!panel.can_activate("main", "save"));
    panel.edit("main", "first", json!("a")).unwrap();
    assert_eq!(
        panel.action("main", "save").unwrap()["action"]["context"]["input"]["choices"],
        json!(["a", "c"])
    );
}

#[test]
fn deleting_local_choices_preserves_indices_until_the_last_slot_is_removed() {
    for (first, last, intermediate) in [(0, 1, json!([null, "b"])), (1, 0, json!(["a"]))] {
        let mut panel = panel();
        panel.apply(&patch("/items", json!([{"id":"A"}]))).unwrap();
        panel.edit("main", "picker", json!(["a", "b"])).unwrap();
        let remove = |index| patch(&format!("/items/0/choices/{index}"), Value::Null);
        panel.apply(&remove(first)).unwrap();
        assert_eq!(
            panel.tree("main").unwrap().children[0].props["value"],
            intermediate
        );
        panel.apply(&remove(last)).unwrap();
        assert!(panel.can_activate("main", "save"));
        check(&panel, "A", json!([]));
    }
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
    for (initial, path, replacement, expected) in [
        (json!("A"), "/items/0", json!("B"), json!("B")),
        (Value::Null, "/items/0/n", json!(1), json!({"n":1})),
        (Value::Null, "/items/0", json!({"n":1}), json!({"n":1})),
    ] {
        let mut panel = Panel::default();
        panel
        .apply(&json!({"version":"1.0","createSurface":{
            "surfaceId":"main","catalogId":BASIC_CATALOG,"dataModel":{"items":[initial]},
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
        panel.apply(&patch(path, replacement)).unwrap();
        assert!(panel.activate_instance("main", old).is_err());
        assert_eq!(
            panel.activate("main", "save").unwrap().unwrap()["action"]["context"]["input"],
            expected
        );
    }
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
    for (path, index, keep_second) in [
        ("/items", 0, false),
        ("/items/0", 0, false),
        ("/items/0/name", 0, false),
        ("/items/0/name", 0, true),
        ("/items/3/name", 3, false),
    ] {
        let mut panel = Panel::default();
        let mut initial = json!({"selection":"original"});
        if index > 0 || keep_second {
            initial["items"] = json!([]);
        }
        panel.apply(&json!({"version":"1.0","createSurface":{
        "surfaceId":"main","catalogId":BASIC_CATALOG,"dataModel":initial,
        "components":[
            {"id":"root","component":"Column","children":["name","rows","save","second"]},
            {"id":"name","component":"TextField","label":"Name","value":{"@path":format!("/items/{index}/name")}},
            {"id":"second","component":"TextField","label":"Second","value":{"@path":"/items/1/name"}},
            {"id":"rows","component":"List","children":{"componentId":"select","path":"/items"}},
            {"id":"select","component":"TextField","label":"Selection","value":{"@path":"/selection"}},
            {"component":"Button","id":"save","child":"label","action":{"event":{
                "name":"save","context":{"input":{"@path":"/selection"}}}}},
            {"component":"Text","id":"label","text":"Save"}
        ]
    }})).unwrap();
        panel.edit("main", "name", json!("A")).unwrap();
        if keep_second {
            panel.edit("main", "second", json!("second")).unwrap();
        }
        let tree = panel.tree("main").unwrap();
        let key = &tree.children[1].children[0].key;
        panel.edit_instance("main", key, json!("for A")).unwrap();
        if initial.get("items").is_some() {
            // The wire forbids index deletion only on a confirmed array.
            assert!(panel.apply(&patch("/items/0", Value::Null)).is_err());
        } else {
            panel.apply(&patch("/items/other", Value::Null)).unwrap();
            assert_eq!(
                panel.action("main", "save").unwrap()["action"]["context"]["input"],
                "for A"
            );
        }
        panel.apply(&patch(path, Value::Null)).unwrap();
        if keep_second {
            let tree = panel.tree("main").unwrap();
            assert_eq!(tree.children[1].children.len(), 2);
            assert_eq!(tree.children[3].props["value"], "second");
        }
        panel.apply(&patch("/items/0/name", json!("B"))).unwrap();
        assert!(panel.edit_instance("main", key, json!("stale")).is_err());
        assert_eq!(
            panel.activate("main", "save").unwrap().unwrap()["action"]["context"]["input"],
            "original"
        );
    }
}

#[test]
fn confirmed_children_replace_only_incompatible_local_parents() {
    let mut panel = Panel::default();
    let field = |path: &str| json!({"id":"field","component":"TextField","label":"Name","value":{"@path":path}});
    panel
        .apply(&json!({"version":"1.0","createSurface":{
            "surfaceId":"main","catalogId":BASIC_CATALOG,"dataModel":{"locked":"server"},
            "components":[
                {"id":"root","component":"Column","children":["field","note"]},
                field("/profile"),
                {"id":"note","component":"TextField","label":"Note","value":{"@path":"/note"}}
            ]
        }}))
        .unwrap();
    panel.edit("main", "field", json!("old")).unwrap();
    panel.edit("main", "note", json!("keep")).unwrap();
    panel
        .apply(&json!({"version":"1.0","updateComponents":{
            "surfaceId":"main","components":[field("/profile/name")]
        }}))
        .unwrap();
    panel
        .apply(&patch("/profile/name", json!("Alice")))
        .unwrap();
    assert!(panel.apply(&patch("/locked/name", json!("Bob"))).is_err());
    let tree = panel.tree("main").unwrap();
    assert_eq!(tree.children[0].props["value"], "Alice");
    assert_eq!(tree.children[1].props["value"], "keep");
}

#[test]
fn changing_a_local_collection_type_releases_its_rows_and_keeps_siblings() {
    for (local, server, expected) in [
        ("name", "0/name", json!([{"name":"Alice"}])),
        ("0/name", "name", json!({"name":"Alice"})),
    ] {
        let mut panel = Panel::default();
        panel.apply(&json!({"version":"1.0","createSurface":{
            "surfaceId":"main","catalogId":BASIC_CATALOG,"dataModel":{"selection":"base"},
            "components":[
                {"id":"root","component":"Column","children":["name","note","list","save"]},
                {"id":"name","component":"TextField","label":"Name","value":{"@path":format!("/form/profile/{local}")}},
                {"id":"note","component":"TextField","label":"Note","value":{"@path":"/form/note"}},
                {"id":"list","component":"List","children":{"componentId":"row","path":"/form/profile"}},
                {"id":"row","component":"TextField","label":"Selection","value":{"@path":"/selection"}},
                {"id":"save","component":"Button","child":"label","action":{"event":{"name":"save","context":{"input":{"@path":"/"}}}}},
                {"id":"label","component":"Text","text":"Save"}
            ]
        }})).unwrap();
        panel.edit("main", "name", json!("A")).unwrap();
        panel.edit("main", "note", json!("keep")).unwrap();
        panel.edit("main", "row", json!("for A")).unwrap();
        let row = &panel.tree("main").unwrap().children[2].children[0].key;
        panel
            .apply(&patch(&format!("/form/profile/{server}"), json!("Alice")))
            .unwrap();
        assert!(panel.edit_instance("main", row, json!("stale")).is_err());
        assert_eq!(
            panel.action("main", "save").unwrap()["action"]["context"]["input"],
            json!({"form":{"profile":expected,"note":"keep"},"selection":"base"})
        );
    }
}

#[test]
fn incomplete_numbers_block_only_actions_reading_the_field_even_after_unmount() {
    let mut panel = Panel::default();
    let root = |children: Value| json!({"id":"root","component":"Column","children":children});
    let fields = root(json!(["list", "save", "cancel"]));
    let list = |children: Value| json!({"id":"list","component":"List","children":children});
    let visible = list(json!({"path":"/amounts","componentId":"amount"}));
    panel.apply(&json!({"version":"1.0","createSurface":{
        "surfaceId":"main","catalogId":BASIC_CATALOG,"dataModel":{"amounts":{"ja":"1","id":"2"}},
        "components":[fields,visible,
            {"id":"amount","component":"TextField","label":"Amount","variant":"number","value":{"@path":"."}},
            {"id":"save","component":"Button","child":"label","action":{"event":{"name":"save","context":{"input":{"@path":"/amounts/ja"}}}}},
            {"id":"cancel","component":"Button","child":"label","action":{"event":{"name":"cancel"}}},
            {"id":"label","component":"Text","text":"OK"}]
    }})).unwrap();
    // Follow the Japanese entry across remounts regardless of map iteration order.
    let amounts = |panel: &Panel| {
        panel
            .tree("main")
            .unwrap()
            .children
            .remove(0)
            .children
            .into_iter()
    };
    let ja = amounts(&panel)
        .find(|field| field.props["value"] == "1")
        .unwrap();
    for (text, valid) in [
        ("-2", true),
        ("-", false),
        ("1.", false),
        ("1e", false),
        ("1e-", false),
        ("1e-2", true),
        ("", true),
    ] {
        assert!(omochi_renderer_core::number_input_text(text));
        let amount = || {
            amounts(&panel)
                .find(|field| field.view_key().1 == ja.view_key().1)
                .unwrap()
        };
        panel
            .edit_instance("main", &amount().key, json!(text))
            .unwrap();
        let input = amount();
        assert_eq!(input.props["value"], text);
        assert_eq!(input.errors.is_empty(), valid);
        for (step, view) in [
            root(json!(["save", "cancel"])),
            list(json!([])),
            fields.clone(),
            visible.clone(),
        ]
        .into_iter()
        .enumerate()
        {
            panel
                .apply(&json!({"version":"1.0","updateComponents":{
                    "surfaceId":"main","components":[view]
                }}))
                .unwrap();
            // "id" is another map entry, including after a static replacement.
            panel
                .apply(&patch("/amounts/id", json!(step.to_string())))
                .unwrap();
            assert!(panel.can_activate("main", "cancel"));
            assert_eq!(
                panel
                    .action("main", "save")
                    .map(|a| a["action"]["context"]["input"].clone()),
                valid.then(|| json!(text))
            );
        }
    }
}

#[test]
fn numeric_aliases_and_slider_ticks_match_shared_submission_cases() {
    let cases: Value = serde_json::from_str(include_str!(
        "../../../../spec/fixtures/a2ui-v1/draft-ownership.json"
    ))
    .unwrap();
    let field = |props: Value, value: Value| {
        let mut panel = Panel::default();
        let mut editor = json!({"id":"field","value":{"@path":"/x"}});
        editor
            .as_object_mut()
            .unwrap()
            .extend(props.as_object().unwrap().clone());
        panel.apply(&json!({"version":"1.0","createSurface":{
            "surfaceId":"main","catalogId":BASIC_CATALOG,"dataModel":{"x":value},
            "components":[
                {"id":"root","component":"Column","children":["field","alias","save"]},editor,
                {"id":"alias","component":"TextField","label":"Alias","value":{"@path":"/x"}},
                {"id":"save","component":"Button","child":"label","action":{"event":{"name":"save","context":{"input":{"@path":"/x"}}}}},
                {"id":"label","component":"Text","text":"Save"}]
        }})).unwrap();
        panel
    };
    let mut panel = field(
        json!({"component":"TextField","variant":"number","label":"Amount"}),
        json!("3"),
    );
    let samples = &cases["numericInput"];
    for value in samples["invalid"]
        .as_array()
        .unwrap()
        .iter()
        .chain([&samples["valid"]])
    {
        panel.edit("main", "alias", value.clone()).unwrap();
        assert_eq!(
            panel.action("main", "save").is_some(),
            value == &samples["valid"],
            "{value}"
        );
    }
    for tick in cases["sliderTicks"].as_array().unwrap() {
        for key in ["valid", "invalid"] {
            let mut panel = field(
                json!({"component":"Slider","min":tick["min"],"max":tick["max"],"steps":tick["steps"]}),
                tick[key].clone(),
            );
            assert_eq!(
                panel.action("main", "save").is_some(),
                key == "valid",
                "{tick} {key}"
            );
        }
    }
    let mut panel = field(json!({"component":"Slider","max":100}), json!(10));
    panel.edit("main", "field", json!(80)).unwrap();
    for component in [
        json!({"id":"field","component":"Slider","max":100,"steps":4,"value":{"@path":"/x"}}),
        json!({"id":"root","component":"Column","children":["save"]}),
    ] {
        panel.apply(&json!({"version":"1.0","updateComponents":{"surfaceId":"main","components":[component]}})).unwrap();
        assert!(panel.action("main", "save").is_none());
    }
}

#[test]
fn date_time_submission_matches_shared_limits() {
    let cases: Vec<Value> = serde_json::from_str(include_str!(
        "../../../../spec/fixtures/a2ui-v1/datetime-limits.json"
    ))
    .unwrap();
    for case in cases {
        let mut panel = Panel::default();
        let mut input = json!({
            "id":"date", "component":"DateTimeInput", "value":{"@path":"/value"}
        });
        let mode = case["mode"].as_str().unwrap();
        if mode != "omitted" {
            input["enableDate"] = matches!(mode, "date" | "datetime").into();
            input["enableTime"] = matches!(mode, "time" | "datetime").into();
        }
        for key in ["min", "max"] {
            if case.get(key).is_some() {
                input[key] = json!({"@path": format!("/{key}")});
            }
        }
        panel.apply(&json!({"version":"1.0","createSurface":{
            "surfaceId":"main","catalogId":BASIC_CATALOG,"dataModel":case,
            "components":[
                {"id":"root","component":"Column","children":["date","save"]},input,
                {"id":"save","component":"Button","child":"label","action":{"event":{"name":"save","context":{"input":{"@path":"/value"}}}}},
                {"id":"label","component":"Text","text":"Save"}]
        }})).unwrap();
        let props = &panel.tree("main").unwrap().children[0].props;
        assert_eq!(props["enableDate"], mode != "time", "{case}");
        assert_eq!(
            props["enableTime"],
            matches!(mode, "time" | "datetime"),
            "{case}"
        );
        assert_eq!(panel.can_activate("main", "save"), case["valid"], "{case}");
    }
}

#[test]
fn daily_bounds_follow_the_selected_day_and_offset_on_confirmation() {
    let mut panel = Panel::default();
    let input = "2026-12-21T14:20:35+09:00";
    panel.apply(&json!({"version":"1.0","createSurface":{
        "surfaceId":"main","catalogId":BASIC_CATALOG,"dataModel":{"latest":"15:30:00"},
        "components":[
            {"id":"root","component":"Column","children":["date","save"]},
            {"id":"date","component":"DateTimeInput","enableDate":true,"enableTime":true,
                "value":{"@path":"/date"},"max":{"@path":"/latest"}},
            {"id":"save","component":"Button","child":"label","action":{"event":{"name":"save","context":{"input":{"@path":"/date"}}}}},
            {"id":"label","component":"Text","text":"Save"}]
    }})).unwrap();
    for separator in ["t", " ", "T"] {
        panel
            .edit("main", "date", json!(input.replace('T', separator)))
            .unwrap();
    }
    for unresolved in [Value::Null, json!(42)] {
        panel.apply(&patch("/latest", unresolved)).unwrap();
        assert!(!panel.can_activate("main", "save"));
    }
    panel
        .apply(
            &json!({"version":"1.0","updateComponents":{"surfaceId":"main","components":[
                {"id":"root","component":"Column","children":["save"]}
            ]}}),
        )
        .unwrap();
    for (upper, valid) in [
        ("2026-12-21T05:20:35Z", true),
        ("2026-12-20t15:30:00Z", false),
        ("2026-12-20 15:30:00Z", false),
        ("2026-12-22t01:00:00Z", true),
        ("2026-12-22 01:00:00Z", true),
        ("05:20:34Z", false),
        ("05:20:35Z", true),
        ("14:20:34", false),
        ("15:30:00", true),
        ("15:30:00Z", false),
    ] {
        panel.apply(&patch("/latest", json!(upper))).unwrap();
        assert_eq!(
            panel
                .action("main", "save")
                .map(|a| a["action"]["context"]["input"].clone()),
            valid.then(|| json!(input)),
            "{upper}"
        );
    }
    panel.apply(&patch("/latest", Value::Null)).unwrap();
    assert!(!panel.can_activate("main", "save"));
}

#[test]
fn recheck_confirmed_inputs_without_blocking_independent_actions() {
    let mut panel = Panel::default();
    let slider =
        |max| json!({"component":"Slider","id":"slider","max":max,"value":{"@path":"/form/level"}});
    panel.apply(&json!({"version":"1.0","createSurface":{
        "surfaceId":"main","catalogId":BASIC_CATALOG,"dataModel":{"form":{"level":10}},
        "components":[
            {"id":"root","component":"Column","children":["save","cancel","slider"]},slider(100),
            {"id":"save","component":"Button","child":"label","action":{"event":{"name":"save","context":{"input":{"@path":"/form"}}}}},
            {"id":"cancel","component":"Button","child":"label","action":{"event":{"name":"cancel"}}},
            {"id":"label","component":"Text","text":"OK"}]
    }})).unwrap();
    panel.edit("main", "slider", json!(80)).unwrap();
    panel.apply(&patch("/form/level", json!(80))).unwrap();
    for max in [50, 80] {
        panel.apply(&json!({"version":"1.0","updateComponents":{"surfaceId":"main","components":[slider(max)]}})).unwrap();
        assert!(panel.can_activate("main", "cancel"));
        assert_eq!(panel.can_activate("main", "save"), max >= 80);
        assert_eq!(
            panel.tree("main").unwrap().children[2].errors.is_empty(),
            max >= 80
        );
    }
}

#[test]
fn recheck_drafts_before_submitting_when_constraints_change() {
    let mut panel = Panel::default();
    let picker = |value: &str| {
        json!({
            "id":"pick","component":"ChoicePicker","label":"Pick","value":{"@path":"/form/pick"},
            "options":[{"label":"A","value":"a"},{"label":value,"value":value}]
        })
    };
    let update = |components: Value| json!({"version":"1.0","updateComponents":{"surfaceId":"main","components":components}});
    let root = |children: Value| json!({"id":"root","component":"Column","children":children});
    let fields = root(json!([
        "save", "summary", "cancel", "date", "pick", "alias", "item"
    ]));
    panel.apply(&json!({"version":"1.0","createSurface":{
        "surfaceId":"main","catalogId":BASIC_CATALOG,
        "dataModel":{"form":{"date":"2026-12-10","pick":["a"]},"min":"2026-12-01"},
        "components":[fields,picker("b"),
            {"id":"alias","component":"TextField","label":"Raw","value":{"@path":"/form/date"}},
            {"id":"item","component":"TextField","label":"Item","value":{"@path":"/form/pick/0"}},
            {"id":"date","component":"DateTimeInput","label":"Date","enableDate":true,
                "value":{"@path":"/form/date"},"min":{"@path":"/min"}},
            {"component":"Button","id":"save","child":"label","action":{"event":{
                "name":"save","context":{"input":{"@path":"/form"}}}}},
            {"component":"Button","id":"summary","child":"label","action":{"event":{
                "name":"summary","userMessage":{"@path":"/form/date"}}}},
            {"component":"Button","id":"cancel","child":"label","action":{"event":{"name":"cancel"}}},
            {"component":"Text","id":"label","text":"OK"}
        ]
    }})).unwrap();
    panel.edit("main", "alias", json!("2026-11-15")).unwrap();
    assert!(!panel.can_activate("main", "save"));
    panel
        .apply(&update(json!([root(json!(["save"]))])))
        .unwrap();
    assert!(!panel.can_activate("main", "save"));
    panel
        .apply(&update(
            json!([{"id":"date","component":"Text","text":"Review"}]),
        ))
        .unwrap();
    assert!(!panel.can_activate("main", "save"));
    panel.apply(&patch("/min", json!("2026-11-01"))).unwrap();
    assert!(panel.can_activate("main", "save"));
    panel.apply(&patch("/min", json!("2026-12-01"))).unwrap();
    assert!(!panel.can_activate("main", "save"));
    // Removing a field from the layout retains its checks, but moving
    // its definition to a new binding releases the old one.
    let mut date = json!({"id":"date","component":"DateTimeInput","label":"Date",
        "enableDate":true,"value":{"@path":"/other"},"min":{"@path":"/min"}});
    panel.apply(&update(json!([date]))).unwrap();
    assert_eq!(
        panel.action("main", "save").unwrap()["action"]["context"]["input"]["date"],
        "2026-11-15"
    );
    date["value"]["@path"] = json!("/form/date");
    panel.apply(&update(json!([fields, date]))).unwrap();
    assert!(!panel.can_activate("main", "save"));
    panel.edit("main", "date", json!("2026-12-15")).unwrap();
    panel.edit("main", "item", json!("x")).unwrap();
    assert!(!panel.can_activate("main", "save"));
    panel.edit("main", "item", json!("b")).unwrap();
    assert!(panel.can_activate("main", "save"));
    panel.edit("main", "pick", json!(["b"])).unwrap();
    assert!(panel.can_activate("main", "save"));
    let confirm = root(json!(["save", "summary", "cancel"]));
    panel.apply(&update(json!([confirm]))).unwrap();
    panel.apply(&patch("/min", json!("2026-12-16"))).unwrap();
    assert!(!panel.can_activate("main", "save"));
    assert!(!panel.can_activate("main", "summary"));
    assert!(panel.can_activate("main", "cancel"));
    panel.apply(&patch("/min", json!("2026-12-14"))).unwrap();
    assert!(panel.can_activate("main", "save"));
    panel.apply(&update(json!([fields]))).unwrap();
    panel.apply(&patch("/min", json!("2026-12-16"))).unwrap();
    let tree = panel.tree("main").unwrap();
    assert!(!tree.children[0].enabled);
    assert!(!tree.children[3].errors.is_empty());
    assert!(panel.activate("main", "summary").is_err());
    assert!(panel.activate("main", "save").is_err());
    assert!(panel.can_activate("main", "cancel"));
    panel.apply(&patch("/min", json!("2026-12-14"))).unwrap();
    assert!(panel.can_activate("main", "save"));
    panel.apply(&update(json!([picker("c")]))).unwrap();
    assert!(panel.activate("main", "save").is_err());
    assert!(panel.can_activate("main", "summary"));
    panel
        .apply(&update(json!([root(json!(["save"]))])))
        .unwrap();
    assert!(panel.activate("main", "save").is_err());
    panel.apply(&update(json!([fields, picker("b")]))).unwrap();
    assert_eq!(
        panel.activate("main", "save").unwrap().unwrap()["action"]["context"]["input"],
        json!({"date":"2026-12-15","pick":["b"]})
    );
    let mut replacement = picker("c");
    replacement["id"] = json!("replacement");
    panel
        .apply(&update(json!([
            root(json!(["save", "replacement"])),
            replacement
        ])))
        .unwrap();
    assert!(!panel.can_activate("main", "save"));
    panel.edit("main", "replacement", json!(["c"])).unwrap();
    assert_eq!(
        panel.activate("main", "save").unwrap().unwrap()["action"]["context"]["input"]["pick"],
        json!(["c"])
    );
}

#[test]
fn rebind_equal_or_disabled_buttons_without_reactivating_old_callbacks() {
    for disabled in [false, true] {
        let button = |path: &str| {
            json!({"id":"root","component":"Button","child":"label",
            "action":{"event":{"name":"save","context":{"input":{"@path":path}}}}})
        };
        let mut panel = Panel::default();
        panel
            .apply(&json!({"version":"1.0","createSurface":{
                "surfaceId":"main","catalogId":BASIC_CATALOG,"dataModel":{"a":"same","b":"same"},
                "components":[button("/a"),{"id":"label","component":"Text","text":"OK"}]
            }}))
            .unwrap();
        let key = panel.tree("main").unwrap().key;
        assert!(panel.can_activate("main", &key));
        if disabled {
            panel.apply(&patch("/a", Value::Null)).unwrap();
            assert!(!panel.can_activate("main", &key));
        }
        panel.apply(&json!({"version":"1.0","updateComponents":{"surfaceId":"main","components":[button("/b")]}})).unwrap();
        panel.apply(&patch("/b", json!("new"))).unwrap();
        assert!(panel.activate_instance("main", &key).is_err());
        assert_eq!(
            panel.activate("main", "root").unwrap().unwrap()["action"]["context"]["input"],
            "new"
        );
    }
}

#[test]
fn redirecting_a_template_releases_bound_and_unbound_inputs_of_the_old_row() {
    for (via_confirm, late_row, save_only) in [
        (false, false, false),
        (true, false, false),
        (true, true, false),
        (true, false, true),
    ] {
        let list = |path: &str| json!({"id":"root","component":"List","children":{"componentId":"row","path":path}});
        let mut panel = Panel::default();
        panel.apply(&json!({"version":"1.0","createSurface":{
        "surfaceId":"main","catalogId":BASIC_CATALOG,
        "dataModel":{"a":[{"id":"A"}],"b":[{"id":"B"}],"selection":"original"},
        "components":[list("/a"),
            {"id":"row","component":"Column","children":["select","local","save"]},
            {"id":"select","component":"TextField","label":"Selection","value":{"@path":"/selection"}},
            {"id":"local","component":"TextField","label":"Local","value":"initial"},
            {"component":"Button","id":"save","child":"label","action":{"event":{
                "name":"save","context":{"id":{"@path":"id"},"input":{"@path":"/selection"}}}}},
            {"component":"Text","id":"label","text":"Save"}
        ]
    }})).unwrap();
        panel.edit("main", "select", json!("for A")).unwrap();
        panel.edit("main", "local", json!("local A")).unwrap();
        let old = panel.tree("main").unwrap().children[0].children[2]
            .key
            .clone();
        if via_confirm {
            panel
                .apply(
                    &json!({"version":"1.0","updateComponents":{"surfaceId":"main","components":[
                      {"id":"root","component":"Text","text":{"@path":"/selection"}}
                    ]}}),
                )
                .unwrap();
            assert_eq!(panel.tree("main").unwrap().props["text"], "for A");
        }
        if late_row {
            panel.apply(&patch("/b", json!([]))).unwrap();
        }
        let mut next = list("/b");
        if save_only {
            next["children"]["componentId"] = json!("save");
        }
        panel.apply(&json!({"version":"1.0","updateComponents":{"surfaceId":"main","components":[next]}})).unwrap();
        if late_row {
            panel.apply(&patch("/b/0/id", json!("B"))).unwrap();
        }
        assert!(panel.activate_instance("main", &old).is_err());

        assert_eq!(
            panel.activate("main", "save").unwrap().unwrap()["action"]["context"],
            json!({"id":"B","input":"original"})
        );
        if save_only {
            panel.apply(&json!({"version":"1.0","updateComponents":{"surfaceId":"main","components":[list("/b")]}})).unwrap();
        }
        assert_eq!(
            panel.tree("main").unwrap().children[0].children[1].props["value"],
            "initial"
        );
        panel.edit("main", "select", json!("for B")).unwrap();
        assert_eq!(
            panel.activate("main", "save").unwrap().unwrap()["action"]["context"],
            json!({"id":"B","input":"for B"})
        );
    }
}

#[test]
fn external_edits_follow_the_owning_template_paths() {
    let create = |items: Value, fields: Value| {
        let mut panel = Panel::default();
        panel.apply(&json!({"version":"1.0","createSurface":{
        "surfaceId":"main","catalogId":BASIC_CATALOG,
        "dataModel":{"items":items,"other":[],"selection":"0"},
        "components":[
            {"id":"root","component":"Column","children":["rows","field","alias","save"]},
            {"id":"rows","component":"List","children":{"path":"/items","componentId":"fields"}},
            {"id":"fields","component":"Column","children":fields},
            {"id":"map","component":"List","children":{"path":".","componentId":"text"}},
            {"id":"text","component":"Text","text":{"@path":"."}},
            {"id":"field","component":"TextField","label":"Name","value":{"@path":"/items/0/ja"}},
            {"id":"limit","component":"TextField","label":"Limit","variant":"number","value":{"@path":"/selection"}},
            {"id":"alias","component":"TextField","label":"Raw","value":{"@path":"/selection"}},
            {"id":"save","component":"Button","child":"label","action":{"event":{"name":"save","context":{"input":{"@path":"/selection"}}}}},
            {"id":"label","component":"Text","text":"Save"}
        ]
    }})).unwrap();
        panel
    };
    let update = |node: Value| json!({"version":"1.0","updateComponents":{"surfaceId":"main","components":[node]}});
    let close = || update(json!({"id":"rows","component":"List","children":[]}));
    let maps = || {
        create(
            json!([{"id":"common","ja":"A"},{"id":"common","ja":"B"}]),
            json!(["map", "limit"]),
        )
    };
    for hidden in [false, true] {
        let mut panel = maps();
        panel.edit("main", "field", json!("draft")).unwrap();
        if hidden {
            panel.apply(&close()).unwrap();
        }
        panel.apply(&patch("/items/1/ja", json!("A"))).unwrap();
        assert_eq!(panel.tree("main").unwrap().children[1].props["value"], "A");
    }

    // Only the hidden number rule belongs to A. Appending B keeps A,
    // replacing A releases the rule without discarding the external edit.
    let mut panel = create(json!(["A"]), json!(["limit"]));
    panel.edit("main", "alias", json!("abc")).unwrap();
    panel.apply(&close()).unwrap();
    panel
        .apply(&update(
            json!({"id":"pick","component":"ChoicePicker","label":"Items",
                "value":{"@path":"/items"},"variant":"multipleSelection",
                "options":[{"label":"A","value":"A"},{"label":"B","value":"B"}]
            }),
        ))
        .unwrap();
    panel
        .apply(&update(
            json!({"id":"root","component":"Column","children":["alias","pick","save"]}),
        ))
        .unwrap();
    assert!(!panel.can_activate("main", "save"));
    panel.edit("main", "pick", json!(["A", "B"])).unwrap();
    assert!(!panel.can_activate("main", "save"));
    panel.edit("main", "pick", json!(["B"])).unwrap();
    assert_eq!(
        panel.action("main", "save").unwrap()["action"]["context"]["input"],
        "abc"
    );

    // The map belongs only to hidden constraints on this absolute binding.
    let mut panel = maps();
    panel.edit("main", "alias", json!("abc")).unwrap();
    panel.apply(&close()).unwrap();
    assert!(!panel.can_activate("main", "save"));
    panel.apply(&patch("/items/1/ja", json!("A"))).unwrap();
    assert_eq!(
        panel.action("main", "save").unwrap()["action"]["context"]["input"],
        "abc"
    );

    for change in [
        patch("/items/0/id", json!("B")),
        patch("/items/0", json!({"id":"B","title":"one"})),
    ] {
        let mut panel = create(json!([{"id":"A","title":"one"}]), json!(["limit"]));
        panel.edit("main", "alias", json!("abc")).unwrap();
        panel.apply(&close()).unwrap();
        assert!(!panel.can_activate("main", "save"));
        panel.apply(&change).unwrap();
        assert_eq!(
            panel.action("main", "save").unwrap()["action"]["context"]["input"],
            "abc"
        );
    }

    let mut panel = maps();
    panel.edit("main", "alias", json!("abc")).unwrap();
    panel
        .apply(&update(
            json!({"id":"root","component":"Column","children":["alias","save"]}),
        ))
        .unwrap();
    assert!(!panel.can_activate("main", "save"));
    panel.apply(&close()).unwrap();
    assert!(!panel.can_activate("main", "save"));
    panel.apply(&update(json!({"id":"rows","component":"List","children":{"path":"/other","componentId":"fields"}}))).unwrap();
    assert_eq!(
        panel.action("main", "save").unwrap()["action"]["context"]["input"],
        "abc"
    );
}

#[test]
fn external_edits_keep_the_map_shape_when_a_display_list_is_hidden() {
    let list = |id: &str, path: &str| json!({"id":id,"component":"List","children":{"componentId":"text","path":path}});
    let update = |components: Value| json!({"version":"1.0","updateComponents":{"surfaceId":"main","components":components}});
    for (hide_first, replacement) in [
        (false, list("second", "/other")),
        (
            true,
            json!({"id":"second","component":"List","children":[]}),
        ),
        (
            true,
            json!({"id":"second","component":"Text","text":"Done"}),
        ),
    ] {
        let mut panel = Panel::default();
        let visible = json!(["list", "field", "save", "second", "identity", "spanish"]);
        let children = if hide_first {
            visible.clone()
        } else {
            json!(["field", "save", "identity", "spanish"])
        };
        panel.apply(&json!({"version":"1.0","createSurface":{
        "surfaceId":"main","catalogId":BASIC_CATALOG,
        "dataModel":{"groups":[{}],"other":[],"labels":{"id":"A","ja":"氏名","es":"Nombre"}},
        "components":[
            {"id":"root","component":"Column","children":children},
            list("list","/labels"), list("nested","/labels"),
            {"id":"second","component":"List","children":{"path":"/groups","componentId":"nested"}},
            {"id":"text","component":"Text","text":{"@path":"."}},
            {"id":"field","component":"TextField","label":"Name","value":{"@path":"/labels/ja"}},
            {"id":"identity","component":"TextField","label":"ID","value":{"@path":"/labels/id"}},
            {"id":"spanish","component":"TextField","label":"Spanish","value":{"@path":"/labels/es"}},
            {"id":"save","component":"Button","child":"label","action":{"event":{
                "name":"save","context":{"input":{"@path":"/labels"}}}}},
            {"id":"label","component":"Text","text":"Save"}
        ]
    }})).unwrap();
        if !hide_first {
            panel.edit("main", "field", json!("draft A")).unwrap();
            panel.edit("main", "identity", json!("B")).unwrap();
            panel.edit("main", "spanish", json!("for B")).unwrap();
            panel
                .apply(&update(json!([
                    {"id":"root","component":"Column","children":visible}
                ])))
                .unwrap();
            // Adding the list cannot transfer the temporary record's edits.
            let save =
                |p: &Panel| p.action("main", "save").unwrap()["action"]["context"]["input"].clone();
            assert_eq!(save(&panel)["es"], "for B");
            panel.edit("main", "identity", json!("A")).unwrap();
            assert_eq!(save(&panel), json!({"id":"A","ja":"draft A","es":"Nombre"}));
            panel.apply(&patch("/labels/id", json!("new"))).unwrap();
            assert_eq!(
                panel.action("main", "save").unwrap()["action"]["context"]["input"]["ja"],
                "氏名"
            );
            panel.edit("main", "field", json!("名前")).unwrap();
            panel.apply(&patch("/labels/id", json!("B"))).unwrap();
            assert_eq!(
                panel.tree("main").unwrap().children[1].props["value"],
                "名前"
            );
        } else {
            panel
                .apply(&update(json!([
                    {"id":"root","component":"Column","children":["save"]}
                ])))
                .unwrap();
        }
        panel
            .apply(&update(json!([
                {"id":"root","component":"Column","children":["field","save","spanish"]}
            ])))
            .unwrap();
        if hide_first {
            panel.apply(&patch("/status", json!("OK"))).unwrap();
            panel.edit("main", "field", json!("名前")).unwrap();
        }
        for (id, redirect, expected) in [
            ("C", None, "名前"),
            ("D", Some(("list", "お名前")), "お名前"),
            ("E", Some(("second", "名前")), "氏名"),
        ] {
            if let Some((source, edit)) = redirect {
                let change = if source == "second" {
                    replacement.clone()
                } else {
                    list(source, "/other")
                };
                panel.apply(&update(json!([change]))).unwrap();
                if source == "second" {
                    // The existing edit saw a map. A new edit at the same time
                    // sees a record after the last template has gone.
                    panel.edit("main", "spanish", json!("nuevo")).unwrap();
                    panel.apply(&patch("/labels/id", json!("new"))).unwrap();
                    let saved = panel.action("main", "save").unwrap();
                    let labels = &saved["action"]["context"]["input"];
                    assert_eq!(labels["ja"], "お名前");
                    assert_eq!(labels["es"], "Nombre");
                }
                panel.edit("main", "field", json!(edit)).unwrap();
            }
            panel.apply(&patch("/labels/id", json!(id))).unwrap();
            assert_eq!(
                panel.action("main", "save").unwrap()["action"]["context"]["input"]["ja"],
                expected
            );
        }
    }
}

#[test]
fn unbound_edits_keep_their_map_roles_until_anonymous_rows_collide() {
    let map = |id: &str, path: &str| json!({"id":id,"component":"List","children":{"path":path,"componentId":"text"}});
    let mut panel = Panel::default();
    panel
        .apply(&json!({"version":"1.0","createSurface":{
            "surfaceId":"main","catalogId":BASIC_CATALOG,
            "dataModel":{"rows":[{"id":"A","v":1},{"id":"A","v":2}],"other":[]},
            "components":[
                {"id":"root","component":"Column","children":["rows","left","right"]},
                {"id":"rows","component":"List","children":{"path":"/rows","componentId":"note"}},
                {"id":"note","component":"TextField","label":"Note","value":"initial"},
                map("left","/rows/0"), map("right","/rows/1"),
                {"id":"text","component":"Text","text":"Label"}
            ]
        }}))
        .unwrap();
    let notes = |p: &Panel| p.tree("main").unwrap().children[0].children.clone();
    for (index, note) in notes(&panel).iter().enumerate() {
        panel
            .edit_instance("main", &note.key, json!(format!("memo-{index}")))
            .unwrap();
    }
    panel
        .apply(
            &json!({"version":"1.0","updateComponents":{"surfaceId":"main","components":[
                map("left","/other"), map("right","/other")
            ]}}),
        )
        .unwrap();
    let values = |p: &Panel| {
        notes(p)
            .into_iter()
            .map(|note| note.props["value"].clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(values(&panel), ["memo-0", "memo-1"]);
    panel.apply(&patch("/rows/1/v", json!(1))).unwrap();
    assert_eq!(values(&panel), ["initial", "initial"]);
}

#[test]
fn child_updates_distinguish_a_deleted_missing_key_from_a_populated_slot() {
    for (binding, path, value, expected) in [
        (
            json!({"@path":"name"}),
            "/groups/0/missing",
            Value::Null,
            "memo",
        ),
        (json!("initial"), "/groups/0/n", json!(1), "initial"),
    ] {
        let mut panel = Panel::default();
        panel.apply(&json!({"version":"1.0","createSurface":{
            "surfaceId":"main","catalogId":BASIC_CATALOG,"dataModel":{"groups":[null]},
            "components":[
                {"id":"root","component":"List","children":{"componentId":"field","path":"/groups"}},
                {"id":"field","component":"TextField","label":"Name","value":binding}
            ]
        }})).unwrap();
        panel.edit("main", "field", json!("memo")).unwrap();
        panel.apply(&patch(path, value)).unwrap();
        assert_eq!(
            panel.tree("main").unwrap().children[0].props["value"],
            expected
        );
    }
}

#[test]
fn filling_a_confirmed_slot_clears_fixed_and_external_edits_alongside_bound_drafts() {
    for (rows, value, before_edit, relative, field) in [
        (json!([null]), json!("initial"), false, true, "n"),
        (
            json!([null]),
            json!({"@path":"/selection"}),
            false,
            true,
            "n",
        ),
        (json!([]), json!({"@path":"/selection"}), false, true, "n"),
        (json!([]), json!({"@path":"/selection"}), true, true, "n"),
        (
            json!({"A":null}),
            json!({"@path":"/selection"}),
            false,
            true,
            "n",
        ),
        (
            json!({"A":null}),
            json!({"@path":"/selection"}),
            false,
            false,
            "id",
        ),
    ] {
        let mut panel = Panel::default();
        panel
        .apply(&json!({"version":"1.0","createSurface":{
            "surfaceId":"main","catalogId":BASIC_CATALOG,"dataModel":{"groups":rows,"selection":"initial"},
            "components":[
                {"id":"root","component":"Column","children":["list","later","note"]},
                {"id":"list","component":"List","children":{"componentId":"row","path":"/groups"}},
                {"id":"later","component":"TextField","label":"Later","value":{"@path":"/groups/1/name"}},
                {"id":"note","component":"TextField","label":"Note","value":{"@path":"/groups/0/note"}},
                {"id":"row","component":"Column","children":["bound","fixed","save"]},
                {"id":"save","component":"Button","child":"label","action":{"event":{
                    "name":"save","context":{"input":{"@path":"/selection"}}}}},
                {"id":"label","component":"Text","text":"Save"},
                {"id":"bound","component":"TextField","label":"Bound","value":{"@path":"name"}},
                {"id":"fixed","component":"TextField","label":"Other","value":value}
            ]
        }}))
        .unwrap();
        if rows == json!([]) {
            panel.edit("main", "later", json!("later")).unwrap();
            if before_edit {
                panel.edit("main", "note", json!("local note")).unwrap();
            }
        }
        let before = panel.tree("main").unwrap();
        let row = &before.children[0].children[0];
        if relative {
            panel
                .edit_instance("main", &row.children[0].key, json!("local name"))
                .unwrap();
        }
        let tree = panel.tree("main").unwrap();
        panel
            .edit_instance(
                "main",
                &tree.children[0].children[0].children[1].key,
                json!("memo"),
            )
            .unwrap();
        if rows == json!([]) && !before_edit {
            panel.edit("main", "note", json!("local note")).unwrap();
        }
        let tree = panel.tree("main").unwrap();
        let save_key = tree.children[0].children[0].children[2].key.clone();
        let array = rows.is_array();
        let path = format!("/groups/{}/{field}", if array { "0" } else { "A" });
        panel.apply(&patch(&path, json!(1))).unwrap();
        let root = panel.tree("main").unwrap();
        let fields = &root.children[0].children[0].children;
        if array {
            assert!(panel.activate_instance("main", &save_key).is_err());
        } else {
            let action = panel.activate_instance("main", &save_key).unwrap().unwrap();
            assert_eq!(action["action"]["context"]["input"], "memo");
        }
        if relative {
            assert_eq!(fields[0].props["value"], "local name");
        }
        assert_eq!(
            fields[1].props["value"],
            if array && !before_edit {
                "initial"
            } else {
                "memo"
            }
        );
    }
}

#[test]
fn map_first_id_and_temporary_array_id_rollback_have_distinct_callbacks() {
    for (groups, row, kept) in [
        (json!({"A":null}), "/groups/A/id", true),
        (json!([{}]), "/groups/0/id", false),
    ] {
        let mut panel = Panel::default();
        panel.apply(&json!({"version":"1.0","createSurface":{
            "surfaceId":"main","catalogId":BASIC_CATALOG,
            "dataModel":{"groups":groups},
            "components":[
                {"id":"root","component":"List","children":{"componentId":"row","path":"/groups"}},
                {"id":"row","component":"Column","children":["field","save"]},
                {"id":"field","component":"TextField","label":"ID","value":{"@path":"id"}},
                {"id":"save","component":"Button","child":"label","action":{"event":{
                    "name":"save","context":{"id":{"@path":"id"}}}}},
                {"id":"label","component":"Text","text":"Save"}
            ]
        }})).unwrap();
        let held = panel.tree("main").unwrap().children[0].children[1]
            .key
            .clone();
        panel.edit("main", "field", json!("tmp")).unwrap();
        if kept {
            assert!(panel.activate_instance("main", &held).is_ok());
        } else {
            let temporary = panel.tree("main").unwrap().children[0].children[1]
                .key
                .clone();
            panel.apply(&patch(row, Value::Null)).unwrap();
            assert!(panel.activate_instance("main", &temporary).is_err());
        }
    }
}

#[test]
fn deleting_a_map_key_does_not_retarget_a_sibling_callback() {
    for removed_value in [json!({"name":"A"}), json!("other"), Value::Null] {
        let mut panel = Panel::default();
        panel
            .apply(&json!({"version":"1.0","createSurface":{
                "surfaceId":"main","catalogId":BASIC_CATALOG,
                "dataModel":{"groups":{"A":removed_value,"B":{"name":"B"}}},
                "components":[
                    {"id":"root","component":"Column","children":["list","outside","independent"]},
                    {"id":"list","component":"List","children":{"componentId":"save","path":"/groups"}},
                    {"id":"outside","component":"TextField","label":"A","value":{"@path":"/groups/A/name"}},
                    {"id":"independent","component":"TextField","label":"B","value":{"@path":"/groups/B/name"}},
                    {"id":"save","component":"Button","child":"label","action":{"event":{
                        "name":"save","context":{"name":{"@path":"name"}}}}},
                    {"id":"label","component":"Text","text":"Save"}
                ]
            }}))
            .unwrap();
        let tree = panel.tree("main").unwrap();
        let removed = &tree.children[0].children[0].key;
        let survivor = &tree.children[0].children[1].key;
        let outside = &tree.children[1].key;
        let independent = &tree.children[2].key;
        panel.apply(&patch("/groups/A", Value::Null)).unwrap();
        assert!(panel.activate_instance("main", removed).is_err());
        assert!(panel.edit_instance("main", outside, json!("late")).is_err());
        assert_eq!(
            panel.activate_instance("main", survivor).unwrap().unwrap()["action"]["context"]["name"],
            "B"
        );
        panel
            .edit_instance("main", independent, json!("updated"))
            .unwrap();
        let tree = panel.tree("main").unwrap();
        assert_ne!(&tree.children[1].key, outside);
        assert_eq!(&tree.children[2].key, independent);
        panel
            .apply(&patch("/groups/A/name", json!("another")))
            .unwrap();
        assert!(panel.activate_instance("main", removed).is_err());
        assert!(panel.edit_instance("main", outside, json!("late")).is_err());
    }
}

#[test]
fn locally_filling_a_vacant_array_row_retires_its_external_edit() {
    for (groups, expected) in [
        (json!([null]), "original"),
        (json!([{}]), "memo"),
        (json!({"A":null}), "memo"),
    ] {
        let mut panel = Panel::default();
        panel.apply(&json!({"version":"1.0","createSurface":{
            "surfaceId":"main","catalogId":BASIC_CATALOG,
            "dataModel":{"groups":groups,"selection":"original"},
            "components":[
                {"id":"root","component":"List","children":{"componentId":"row","path":"/groups"}},
                {"id":"row","component":"Column","children":["field","note","save"]},
                {"id":"field","component":"TextField","label":"Name","value":{"@path":"/selection"}},
                {"id":"note","component":"TextField","label":"Note","value":{"@path":"note"}},
                {"id":"save","component":"Button","child":"label","action":{"event":{
                    "name":"save","context":{"input":{"@path":"/selection"},"note":{"@path":"note"}}}}},
                {"id":"label","component":"Text","text":"Save"}
            ]
        }})).unwrap();
        panel.edit("main", "field", json!("memo")).unwrap();
        let old_save = panel.tree("main").unwrap().children[0].children[2]
            .key
            .clone();
        panel.edit("main", "note", json!("added")).unwrap();
        if expected == "original" {
            assert!(panel.activate_instance("main", &old_save).is_err());
        }
        assert_eq!(
            panel.action("main", "save").unwrap()["action"]["context"],
            json!({"input":expected,"note":"added"})
        );
    }
}

#[test]
fn a_map_row_does_not_inherit_an_array_vacancy() {
    let mut panel = Panel::default();
    panel.apply(&json!({"version":"1.0","createSurface":{
        "surfaceId":"main","catalogId":BASIC_CATALOG,
        "dataModel":{"groups":[null],"selection":"original"},
        "components":[
            {"id":"root","component":"List","children":{"componentId":"row","path":"/groups"}},
            {"id":"row","component":"Column","children":["field","save"]},
            {"id":"field","component":"TextField","label":"Name","value":{"@path":"/selection"}},
            {"id":"save","component":"Button","child":"label","action":{"event":{
                "name":"save","context":{"input":{"@path":"/selection"}}}}},
            {"id":"label","component":"Text","text":"Save"}
        ]
    }})).unwrap();
    panel.apply(&patch("/groups", json!({"0":null}))).unwrap();
    panel.edit("main", "field", json!("memo")).unwrap();
    panel.apply(&patch("/groups/0/n", json!(1))).unwrap();
    assert_eq!(
        panel.action("main", "save").unwrap()["action"]["context"]["input"],
        "memo"
    );
}

#[test]
fn hidden_absolute_lists_follow_their_displayed_parent() {
    let transitions: Value = serde_json::from_str(include_str!(
        "../../../../spec/fixtures/a2ui-v1/template-owners.json"
    ))
    .unwrap();
    let show = |children: Value| {
        json!({"version":"1.0","updateComponents":{"surfaceId":"main",
        "components":[{"id":"root","component":"Column","children":children}]}})
    };
    let create = |groups: &Value| {
        json!({"version":"1.0","createSurface":{
            "surfaceId":"main","catalogId":BASIC_CATALOG,
            "dataModel":{"groups":groups,"labels":{"id":"A","ja":"initial"},"choices":["Red"]},
            "components":[
                {"id":"root","component":"Column","children":["groups"]},
                {"id":"groups","component":"List","children":{"componentId":"inner","path":"/groups"}},
                {"id":"inner","component":"List","children":{"componentId":"text","path":"/labels"}},
                {"id":"text","component":"Text","text":{"@path":"."}},
                {"id":"choices","component":"List","children":{"componentId":"inner","path":"/choices"}},
                {"id":"picker","component":"List","children":{"componentId":"pick","path":"/groups"}},
                {"id":"pick","component":"ChoicePicker","label":"Pick","value":{"@path":"/choices"},"variant":"multipleSelection",
                  "options":[{"label":"Red","value":"Red"},{"label":"Blue","value":"Blue"}]},
                {"id":"field","component":"TextField","label":"Name","value":{"@path":"/labels/ja"}},
                {"id":"fill","component":"TextField","label":"Fill","value":{"@path":"/groups/0/n"}},
                {"id":"save","component":"Button","child":"label","action":{"event":{"name":"save","context":{"input":{"@path":"/labels"}}}}},
                {"id":"label","component":"Text","text":"Save"}
            ]
        }})
    };
    let saved = |mut panel: Panel| {
        panel.apply(&show(json!(["field", "save"]))).unwrap();
        panel.edit("main", "field", json!("draft")).unwrap();
        panel.apply(&patch("/labels/id", json!("B"))).unwrap();
        panel.action("main", "save").unwrap()["action"]["context"]["input"].clone()
    };
    for case in transitions.as_array().unwrap() {
        let mut panel = Panel::default();
        panel.apply(&create(&case["before"])).unwrap();
        panel.apply(&show(json!([]))).unwrap();
        panel
            .apply(&patch(
                case["path"].as_str().unwrap_or("/groups"),
                case["after"].clone(),
            ))
            .unwrap();
        assert_eq!(
            saved(panel),
            json!({"id":"B","ja":case["expected"]}),
            "{case}"
        );
    }
    let mut panel = Panel::default();
    let mut surface = create(&json!({"A":null}));
    let nodes = surface["createSurface"]["components"]
        .as_array_mut()
        .unwrap();
    nodes[1]["children"]["componentId"] = json!("maprow");
    nodes.push(json!({"id":"maprow","component":"Column","children":["mapnote","inner"]}));
    nodes.push(
        json!({"id":"mapnote","component":"TextField","label":"Note","value":{"@path":"name"}}),
    );
    panel.apply(&surface).unwrap();
    panel.edit("main", "mapnote", json!("note")).unwrap();
    panel.apply(&show(json!([]))).unwrap();
    panel.apply(&patch("/groups/A/n", json!(1))).unwrap();
    assert_eq!(saved(panel), json!({"id":"B","ja":"draft"}));

    let mut panel = Panel::default();
    let mut surface = create(&json!([{"id":"X"}]));
    surface["createSurface"]["components"][0]["children"] = json!(["picker"]);
    panel.apply(&surface).unwrap();
    panel.edit("main", "pick", json!(["Blue"])).unwrap();
    panel.apply(&show(json!(["choices"]))).unwrap();
    panel.apply(&show(json!([]))).unwrap();
    panel.apply(&patch("/groups/0/id", json!("Y"))).unwrap();
    assert_eq!(saved(panel), json!({"id":"B","ja":"initial"}));

    for local in [false, true] {
        let mut panel = Panel::default();
        panel.apply(&create(&json!([null]))).unwrap();
        panel.apply(&show(json!(["fill"]))).unwrap();
        if local {
            panel.edit("main", "fill", json!("first")).unwrap();
        } else {
            panel.apply(&patch("/groups/0/n", json!("first"))).unwrap();
        }
        assert_eq!(
            panel.tree("main").unwrap().children[0].props["value"],
            "first"
        );
        assert_eq!(saved(panel), json!({"id":"B","ja":"initial"}));
    }

    let mut panel = Panel::default();
    let mut surface = create(&json!([]));
    let nodes = surface["createSurface"]["components"]
        .as_array_mut()
        .unwrap();
    nodes[0]["children"] = json!(["groups", "later"]);
    nodes[2]["children"]["path"] = json!("labels");
    nodes.push(json!({"id":"later","component":"TextField","label":"Later",
        "value":{"@path":"/groups/1/name"}}));
    nodes.iter_mut().find(|node| node["id"] == "field").unwrap()["value"]["@path"] =
        json!("/groups/0/labels/ja");
    nodes.iter_mut().find(|node| node["id"] == "save").unwrap()["action"]["event"]["context"]["input"]
        ["@path"] = json!("/groups/0/labels");
    panel.apply(&surface).unwrap();
    panel.edit("main", "later", json!("later")).unwrap();
    panel.apply(&show(json!(["later"]))).unwrap();
    panel
        .apply(&patch("/groups/0/labels", json!({"id":"A","ja":"initial"})))
        .unwrap();
    panel.apply(&show(json!(["field", "save"]))).unwrap();
    panel.edit("main", "field", json!("draft")).unwrap();
    panel
        .apply(&patch("/groups/0/labels/id", json!("B")))
        .unwrap();
    assert_eq!(
        panel.action("main", "save").unwrap()["action"]["context"]["input"],
        json!({"id":"B","ja":"initial"})
    );

    let mut panel = Panel::default();
    let mut surface = create(&json!([null]));
    surface["createSurface"]["components"][1]["children"]["componentId"] = json!("field");
    panel.apply(&surface).unwrap();
    panel.edit("main", "field", json!("for null row")).unwrap();
    panel.apply(&show(json!(["save"]))).unwrap();
    panel.apply(&patch("/groups/0/n", json!(1))).unwrap();
    assert_eq!(
        panel.action("main", "save").unwrap()["action"]["context"]["input"],
        json!({"id":"A","ja":"initial"}),
    );

    let mut panel = Panel::default();
    let mut surface = create(&json!([{}]));
    surface["createSurface"]["dataModel"]["choices"] = json!(["Red", "Blue"]);
    surface["createSurface"]["components"][0]["children"] = json!(["picker"]);
    panel.apply(&surface).unwrap();
    panel.edit("main", "pick", json!(["Blue"])).unwrap();
    panel.apply(&show(json!(["choices"]))).unwrap();
    panel.apply(&show(json!([]))).unwrap();
    panel.apply(&patch("/choices/0", json!("Red"))).unwrap();
    assert_eq!(saved(panel), json!({"id":"B","ja":"initial"}));

    let mut panel = Panel::default();
    let mut surface = create(&json!([]));
    let duplicate = json!({"n":1,"items":["a"]});
    surface["createSurface"]["dataModel"]["box"] =
        json!({"groups":[duplicate,{"n":2,"items":["a"]}]});
    surface["createSurface"]["components"][1]["children"]["path"] = json!("/box/groups/0/items");
    panel.apply(&surface).unwrap();
    panel.apply(&show(json!([]))).unwrap();
    panel
        .apply(&patch("/box", json!({"groups":[duplicate,duplicate]})))
        .unwrap();
    assert_eq!(saved(panel), json!({"id":"B","ja":"initial"}));
}

#[test]
fn a_hidden_template_belongs_to_its_confirmed_parent() {
    let (_, mut surface) = ownership_fixture();
    let labels = json!({"id":"A","ja":"initial"});
    let original = json!([{"id":"A","labels":labels}]);
    let anonymous = json!([{"labels":labels}]);
    for component in surface["components"].as_array_mut().unwrap() {
        match component["id"].as_str().unwrap() {
            "root" => component["id"] = json!("orders"),
            "inner" => component["children"]["path"] = json!("labels"),
            "field" => component["value"]["@path"] = json!("/orders/0/labels/ja"),
            "save" => {
                component["action"]["event"]["context"] =
                    json!({"input":{"@path":"/orders/0/labels"}})
            }
            _ => {}
        }
    }
    surface["components"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":"root","component":"Column","children":["orders"]}));
    let gap = json!([null]);
    let refill = |clear| vec![clear, patch("/orders", anonymous.clone())];
    let show = |children: Value| {
        json!({"version":"1.0","updateComponents":{"surfaceId":"main","components":[
            {"id":"root","component":"Column","children":children}
        ]}})
    };
    for (initial, changes, expected) in [
        (&original, vec![patch("/orders/0/id", json!("A"))], "draft"),
        (
            &original,
            vec![patch("/orders/0/id", json!("B"))],
            "initial",
        ),
        (&original, vec![patch("/orders", original.clone())], "draft"),
        (
            &original,
            vec![patch("/orders", json!([{"id":"B","labels":labels}]))],
            "initial",
        ),
        (&anonymous, refill(patch("/orders", gap.clone())), "initial"),
        (&gap, refill(patch("/orders", gap.clone())), "initial"),
        (
            &gap,
            refill(patch("/orders/0/labels/ja", Value::Null)),
            "initial",
        ),
    ] {
        surface["dataModel"]["orders"] = initial.clone();
        let mut panel = Panel::default();
        panel
            .apply(&json!({"version":"1.0","createSurface":surface}))
            .unwrap();
        if initial == &gap {
            panel.apply(&show(json!(["field"]))).unwrap();
            panel.edit("main", "field", json!("created")).unwrap();
            panel.apply(&show(json!(["orders"]))).unwrap();
        }
        panel.apply(&show(json!(["field", "save"]))).unwrap();
        for change in &changes {
            panel.apply(change).unwrap();
        }
        panel.edit("main", "field", json!("draft")).unwrap();
        panel
            .apply(&patch("/orders/0/labels/id", json!("B")))
            .unwrap();
        assert_eq!(
            panel.action("main", "save").unwrap()["action"]["context"]["input"],
            json!({"id":"B","ja":expected}),
            "{changes:?}"
        );
    }
}

#[test]
fn hiding_a_map_cannot_break_a_chain_of_temporary_ids() {
    let root = |children: Value| json!({"id":"root","component":"Column","children":children});
    let fields = json!(["identity", "list", "name", "save"]);
    let mut panel = Panel::default();
    let create = json!({"version":"1.0","createSurface":{
        "surfaceId":"main","catalogId":BASIC_CATALOG,
        "dataModel":{"labels":{"id":"A","items":[{}]},"other":{"id":"X","name":"original"}},
        "components":[
            root(fields.clone()),
            {"id":"identity","component":"TextField","label":"ID","value":{"@path":"/labels/id"}},
            {"id":"map","component":"List","children":{"path":"/labels","componentId":"text"}},
            {"id":"list","component":"List","children":{"path":"/labels/items","componentId":"row"}},
            {"id":"row","component":"Column","children":["otherId","note"]},
            {"id":"note","component":"TextField","label":"Note","value":"initial"},
            {"id":"otherId","component":"TextField","label":"Other ID","value":{"@path":"/other/id"}},
            {"id":"name","component":"TextField","label":"Name","value":{"@path":"/other/name"}},
            {"id":"save","component":"Button","child":"text","action":{"event":{
                "name":"save","context":{"input":{"@path":"/other"}}}}},
            {"id":"text","component":"Text","text":"Save"}
        ]
    }});
    let toggle_map = |panel: &mut Panel| {
        for children in [
            json!(["map", "identity", "list", "name", "save"]),
            fields.clone(),
        ] {
            panel.apply(&json!({"version":"1.0","updateComponents":{"surfaceId":"main","components":[root(children)]}})).unwrap();
        }
    };
    panel.apply(&create).unwrap();
    panel.edit("main", "identity", json!("B")).unwrap();
    panel.edit("main", "otherId", json!("Y")).unwrap();
    panel.edit("main", "name", json!("for Y")).unwrap();
    toggle_map(&mut panel);
    let saved = |p: &Panel| p.action("main", "save").unwrap()["action"]["context"]["input"].clone();
    assert_eq!(saved(&panel), json!({"id":"Y","name":"for Y"}));
    panel.edit("main", "identity", json!("A")).unwrap();
    assert_eq!(saved(&panel), json!({"id":"X","name":"original"}));

    // Only the unbound field depends on the ID in these cases.
    let note = |p: &Panel| {
        occurrence(&p.tree("main").unwrap(), &json!({"id":"note","index":0})).props["value"].clone()
    };
    for temporary in [true, false] {
        let mut panel = Panel::default();
        panel.apply(&create).unwrap();
        if temporary {
            panel.edit("main", "identity", json!("B")).unwrap();
        }
        panel.edit("main", "note", json!("draft")).unwrap();
        toggle_map(&mut panel);
        assert_eq!(note(&panel), "draft");
        if temporary {
            panel.edit("main", "identity", json!("A")).unwrap();
        } else {
            panel.apply(&patch("/labels/id", json!("B"))).unwrap();
        }
        assert_eq!(note(&panel), "initial", "temporary={temporary}");
        // Subsequent edits belong to the map, even with the list hidden.
        panel.edit("main", "note", json!("map edit")).unwrap();
        if !temporary {
            panel.apply(&json!({"version":"1.0","updateComponents":{"surfaceId":"main","components":[
                {"id":"map","component":"List","children":{"path":"/other","componentId":"text"}}
            ]}})).unwrap();
        }
        panel.apply(&patch("/labels/id", json!("C"))).unwrap();
        assert_eq!(note(&panel), "map edit");
    }
}

#[test]
fn redirecting_a_display_list_keeps_the_owner_of_a_shared_editor() {
    let display = |path: &str| json!({"id":"display","component":"List","children":{"componentId":"text","path":path}});
    let mut panel = Panel::default();
    panel
        .apply(&json!({"version":"1.0","createSurface":{
            "surfaceId":"main","catalogId":BASIC_CATALOG,
            "dataModel":{"a":[{"name":"A"}],"b":[{"name":"B"}]},
            "components":[
                {"id":"root","component":"Column","children":["display","editor","save"]},
                display("/a"), {"id":"text","component":"Text","text":{"@path":"name"}},
                {"id":"editor","component":"List","children":{"componentId":"field","path":"/a"}},
                {"id":"field","component":"TextField","label":"Name","value":{"@path":"name"}},
                {"component":"Button","id":"save","child":"label","action":{"event":{
                    "name":"save","context":{"input":{"@path":"/a/0/name"}}}}},
                {"component":"Text","id":"label","text":"Save"}
            ]
        }}))
        .unwrap();
    panel.edit("main", "field", json!("edited")).unwrap();
    panel.apply(&json!({"version":"1.0","updateComponents":{"surfaceId":"main","components":[display("/b")]}})).unwrap();
    let tree = panel.tree("main").unwrap();
    assert_eq!(tree.children[0].children[0].props["text"], "B");
    assert_eq!(tree.children[1].children[0].props["value"], "edited");
    assert_eq!(
        panel.activate("main", "save").unwrap().unwrap()["action"]["context"]["input"],
        "edited"
    );
}

#[test]
fn remounted_and_nested_lists_release_hidden_inputs_before_rows_arrive() {
    for nested in [false, true] {
        for delayed in [false, true] {
            let mut panel = Panel::default();
            let rows = |id: &str| {
                if nested {
                    json!([{"rows":[{"id":id}]}])
                } else {
                    json!([{"id":id}])
                }
            };
            let list = |path: &str, child: &str| {
                json!({"id":"items","component":"List",
                "children":{"componentId":if nested {"inner"} else {child},"path":path}})
            };
            let inner = |child: &str| json!({"id":"inner","component":"List","children":{"componentId":child,"path":"rows"}});
            let update = |components: Value| json!({"version":"1.0","updateComponents":{"surfaceId":"main","components":components}});
            panel.apply(&json!({"version":"1.0","createSurface":{
                "surfaceId":"main","catalogId":BASIC_CATALOG,
                "dataModel":{"a":rows("A"),"b":if delayed {json!([])} else {rows("B")},"selection":"original"},
                "components":[
                    {"id":"root","component":"Column","children":["items"]},
                    list("/a","row"),inner("row"),
                    {"id":"row","component":"Column","children":["field","save"]},
                    {"id":"field","component":"TextField","label":"Selection","value":{"@path":"/selection"}},
                    {"component":"Button","id":"save","child":"label","action":{"event":{
                        "name":"save","context":{"id":{"@path":"id"},"input":{"@path":"/selection"}}}}},
                    {"component":"Text","id":"label","text":"Save"}
                ]
            }})).unwrap();
            panel.edit("main", "field", json!("for A")).unwrap();
            panel
                .apply(&update(
                    json!([{"id":"root","component":"Text","text":{"@path":"/selection"}}]),
                ))
                .unwrap();
            assert_eq!(panel.tree("main").unwrap().props["text"], "for A");
            let child = if delayed { "row" } else { "save" };
            panel
                .apply(&update(json!([
                    {"id":"root","component":"Column","children":["wrapper"]},
                    {"id":"wrapper","component":"Card","child":"items"},
                    list("/b",child),inner(child)
                ])))
                .unwrap();
            if delayed {
                panel.apply(&patch("/b/0", rows("B")[0].clone())).unwrap();
            }
            assert_eq!(
                panel.activate("main", "save").unwrap().unwrap()["action"]["context"],
                json!({"id":"B","input":"original"})
            );
            if delayed {
                panel.edit("main", "field", json!("for B")).unwrap();
            }
        }
    }
}

#[test]
fn only_the_owning_row_can_submit_a_shared_absolute_draft() {
    for (field, path) in [
        ("/form/selection", "/form"),
        ("/form/selection", "/form/selection"),
        ("/items/0/selection", "/items/0/selection"),
        ("/items/0/selection", "/items/0"),
    ] {
        let mut panel = Panel::default();
        panel.apply(&json!({"version":"1.0","createSurface":{
            "surfaceId":"main","catalogId":BASIC_CATALOG,
            "dataModel":{"items":[{"id":"A","selection":"initial"},{"id":"B"}],"form":{"selection":"initial"}},
            "components":[
                {"id":"root","component":"List","children":{"componentId":"row","path":"/items"}},
                {"id":"row","component":"Column","children":["field","save"]},
                {"id":"field","component":"TextField","label":"Selection","value":{"@path":field}},
                {"component":"Button","id":"save","child":"label","action":{"event":{
                    "name":"save","context":{"id":{"@path":"id"},"input":{"@path":path}}}}},
                {"component":"Text","id":"label","text":"Save"}
            ]
        }})).unwrap();
        let rows = panel.tree("main").unwrap().children;
        let a = &rows[0].children;
        let b = &rows[1].children;
        panel
            .edit_instance("main", &a[0].key, json!("for A"))
            .unwrap();
        assert!(panel.activate_instance("main", &a[1].key).is_ok());
        assert!(!panel.tree("main").unwrap().children[1].children[1].enabled);
        assert!(panel.activate_instance("main", &b[1].key).is_err());
        panel.apply(&patch(field, json!("confirmed"))).unwrap();
        assert!(panel.activate_instance("main", &b[1].key).is_ok());
    }
}

#[test]
fn rolling_back_an_id_from_another_list_discards_only_its_dependents() {
    let mut panel = Panel::default();
    panel.apply(&json!({"version":"1.0","createSurface":{
        "surfaceId":"main","catalogId":BASIC_CATALOG,
        "dataModel":{"orders":[{"id":"1"}],"groups":[{"id":"A","name":"A"}],"note":"original"},
        "components":[
            {"id":"root","component":"Column","children":["orders","groups","save","standalone"]},
            {"id":"orders","component":"List","children":{"componentId":"identity","path":"/orders"}},
            {"id":"identity","component":"TextField","label":"ID","value":{"@path":"/groups/0/id"}},
            {"id":"groups","component":"List","children":{"componentId":"group","path":"/groups"}},
            {"id":"group","component":"Column","children":["name","note","early","late","flag"]},
            {"id":"early","component":"TextField","label":"Early","value":"initial"},
            {"id":"late","component":"TextField","label":"Late","value":"initial"},
            {"id":"name","component":"TextField","label":"Name","value":{"@path":"name"}},
            {"id":"flag","component":"CheckBox","label":"Flag","value":{"@path":"ok"}},
            {"id":"standalone","component":"TextField","label":"Name outside the list","value":{"@path":"/groups/0/name"}},
            {"id":"note","component":"TextField","label":"Note","value":{"@path":"/note"}},
            {"id":"save","component":"Button","child":"label","action":{"event":{
                "name":"save","context":{"group":{"@path":"/groups/0"},"note":{"@path":"/note"}}}}},
            {"id":"label","component":"Text","text":"Save"}
        ]
    }})).unwrap();
    let save =
        |p: &Panel| p.activate("main", "save").unwrap().unwrap()["action"]["context"].clone();
    let locals = |p: &Panel| {
        let tree = p.tree("main").unwrap();
        let row = &tree.children[1].children[0].children;
        json!([row[2].props["value"], row[3].props["value"]])
    };
    panel.edit("main", "note", json!("for A")).unwrap();
    panel.edit("main", "early", json!("for A")).unwrap();
    panel
        .edit("main", "standalone", json!("standalone"))
        .unwrap();
    let flag = |p: &Panel| p.tree("main").unwrap().children[1].children[0].children[4].view_id();
    let previous_view = flag(&panel);
    panel.edit("main", "identity", json!("B")).unwrap();
    assert_ne!(flag(&panel), previous_view);
    assert_eq!(
        save(&panel),
        json!({"group":{"id":"B","name":"A"},"note":"original"})
    );
    panel.edit("main", "name", json!("for B")).unwrap();
    panel.edit("main", "late", json!("for B")).unwrap();
    panel.apply(&patch("/orders/0/progress", json!(1))).unwrap();
    assert_eq!(locals(&panel), json!(["initial", "for B"]));
    assert_eq!(
        save(&panel),
        json!({"group":{"id":"B","name":"for B"},"note":"original"})
    );
    let held = panel.tree("main").unwrap().children[2].key.clone();
    panel.apply(&patch("/orders/0/id", json!("2"))).unwrap();
    assert_eq!(locals(&panel), json!(["for A", "initial"]));
    assert!(panel.activate_instance("main", &held).is_err());
    assert_eq!(
        save(&panel),
        json!({"group":{"id":"A","name":"A"},"note":"for A"})
    );
    for from_server in [true, false] {
        panel.edit("main", "identity", json!("B")).unwrap();
        panel.edit("main", "late", json!("for B")).unwrap();
        if from_server {
            panel.apply(&patch("/groups/0/id", json!("A"))).unwrap();
        } else {
            panel.edit("main", "identity", json!("A")).unwrap();
        }
        assert_eq!(locals(&panel), json!(["for A", "initial"]));
    }
}

#[test]
fn a_save_all_button_in_any_row_can_submit_the_whole_edited_list() {
    let mut panel = Panel::default();
    panel.apply(&json!({"version":"1.0","createSurface":{
        "surfaceId":"main","catalogId":BASIC_CATALOG,
        "dataModel":{"items":[{"id":"A","selection":"a"},{"id":"B","selection":"b"}]},
        "components":[
            {"id":"root","component":"List","children":{"componentId":"row","path":"/items"}},
            {"id":"row","component":"Column","children":["field","save"]},
            {"id":"field","component":"TextField","label":"Selection","value":{"@path":"selection"}},
            {"component":"Button","id":"save","child":"label","action":{"event":{
                "name":"saveAll","context":{"input":{"@path":"/items"}}}}},
            {"component":"Text","id":"label","text":"Save all"}
        ]
    }})).unwrap();
    let rows = panel.tree("main").unwrap().children;
    let mut expected = json!([{"id":"A","selection":"a"},{"id":"B","selection":"b"}]);
    for (i, value) in ["edited A", "edited B"].iter().enumerate() {
        panel
            .edit_instance("main", &rows[i].children[0].key, json!(value))
            .unwrap();
        expected[i]["selection"] = json!(value);
        for row in &rows {
            let save = panel
                .activate_instance("main", &row.children[1].key)
                .unwrap()
                .unwrap();
            assert_eq!(save["action"]["context"]["input"], expected);
        }
    }
}

fn occurrence<'a>(root: &'a Node, target: &Value) -> &'a Node {
    let mut remaining = target["index"].as_u64().unwrap();
    let mut pending = vec![root];
    while let Some(node) = pending.pop() {
        if node.id == target["id"] {
            if remaining == 0 {
                return node;
            }
            remaining -= 1;
        }
        pending.extend(node.children.iter().rev());
    }
    panic!("absent occurrence: {target}");
}

fn ownership_fixture() -> (Value, Value) {
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../../spec/fixtures/a2ui-v1/draft-ownership.json"
    ))
    .unwrap();
    let mut surface = fixture["surface"].clone();
    surface["catalogId"] = json!(BASIC_CATALOG);
    surface["surfaceId"] = json!("main");
    (fixture, surface)
}

#[test]
fn nested_absolute_edits_belong_to_every_enclosing_row() {
    let (fixture, surface) = ownership_fixture();
    for case in fixture["cases"].as_array().unwrap() {
        let mut panel = Panel::default();
        panel
            .apply(&json!({"version":"1.0","createSurface":surface}))
            .unwrap();
        let edit = &fixture["edit"];
        let button = &fixture["click"];
        let first = panel.tree("main").unwrap();
        panel
            .edit_instance("main", &occurrence(&first, edit).key, edit["value"].clone())
            .unwrap();
        let old = panel.tree("main").unwrap();
        let stale = &occurrence(&old, button).key;
        assert_eq!(occurrence(&old, edit).props["value"], edit["value"]);
        let server = &case["server"];
        panel
            .apply(&patch(
                server["path"].as_str().unwrap(),
                server["value"].clone(),
            ))
            .unwrap();
        let current = panel.tree("main").unwrap();
        assert_eq!(occurrence(&current, edit).props["value"], case["display"]);
        if case["display"] != edit["value"] {
            assert!(panel.activate_instance("main", stale).is_err());
        }
        assert_eq!(
            panel
                .activate_instance("main", &occurrence(&current, button).key)
                .unwrap()
                .unwrap()["action"]["context"],
            case["context"]
        );
    }
}

#[test]
fn a_hidden_template_cannot_reassign_a_shared_edit_on_local_replacement() {
    let mut panel = Panel::default();
    let root = json!({"id":"root","component":"Column","children":["pick","rows"]});
    let update = |component: Value| json!({"version":"1.0","updateComponents":{"surfaceId":"main","components":[component]}});
    panel.apply(&json!({"version":"1.0","createSurface":{
        "surfaceId":"main","catalogId":BASIC_CATALOG,
        "dataModel":{"items":["A"],"selection":"base"},
        "components":[root,{"id":"pick","component":"ChoicePicker","label":"Pick","value":{"@path":"/items"},
            "options":[{"label":"A","value":"A"},{"label":"B","value":"B"}]},
            {"id":"rows","component":"List","children":{"componentId":"row","path":"/items"}},
            {"id":"row","component":"Column","children":["field","save"]},
            {"id":"field","component":"TextField","label":"Value","value":{"@path":"/selection"}},
            {"id":"save","component":"Button","child":"label","action":{"event":{"name":"save","context":{"id":{"@path":"."},"input":{"@path":"/selection"}}}}},
            {"id":"label","component":"Text","text":"Save"}]
    }})).unwrap();
    panel.edit("main", "field", json!("for A")).unwrap();
    panel
        .apply(&update(
            json!({"id":"root","component":"Column","children":["pick"]}),
        ))
        .unwrap();
    panel.edit("main", "pick", json!(["B"])).unwrap();
    panel.apply(&update(root)).unwrap();
    assert_eq!(
        panel.activate("main", "save").unwrap().unwrap()["action"]["context"],
        json!({"id":"B","input":"base"})
    );
}

#[test]
fn standalone_edits_can_replace_the_same_binding_and_local_keys_are_independent() {
    let mut panel = Panel::default();
    panel.apply(&json!({"version":"1.0","createSurface":{
        "surfaceId":"main","catalogId":BASIC_CATALOG,
        "dataModel":{"items":[{"id":"A","name":"orig"}],"$local":{"id":"A","note":""}},
        "components":[{"id":"root","component":"List","children":{"componentId":"field","path":"/items"}},
            {"id":"field","component":"TextField","label":"Name","value":{"@path":"name"}},
            {"id":"save","component":"Button","child":"label","action":{"event":{"name":"save","context":{"name":{"@path":"/items/0/name"},"note":{"@path":"/$local/note"}}}}},
            {"id":"label","component":"Text","text":"Save"}]
    }})).unwrap();
    panel.edit("main", "field", json!("first")).unwrap();
    panel.apply(&json!({"version":"1.0","updateComponents":{"surfaceId":"main","components":[
        {"id":"root","component":"Column","children":["direct","note","save"]},
        {"id":"direct","component":"TextField","label":"Name","value":{"@path":"/items/0/name"}},
        {"id":"note","component":"TextField","label":"Note","value":{"@path":"/$local/note"}}
    ]}})).unwrap();
    panel.edit("main", "direct", json!("second")).unwrap();
    panel.edit("main", "note", json!("draft")).unwrap();
    panel.apply(&patch("/$local/id", json!("B"))).unwrap();
    assert_eq!(
        panel.activate("main", "save").unwrap().unwrap()["action"]["context"],
        json!({"name":"second","note":"draft"})
    );
    panel.apply(&patch("/items/0/id", json!("B"))).unwrap();
    assert_eq!(
        panel.activate("main", "save").unwrap().unwrap()["action"]["context"]["name"],
        "orig"
    );
}

#[test]
fn a_second_order_cannot_submit_a_draft_owned_by_the_first_order() {
    let (_, mut surface) = ownership_fixture();
    surface["dataModel"]["orders"] = json!([{"id":"A"},{"id":"B"}]);
    let mut panel = Panel::default();
    panel
        .apply(&json!({"version":"1.0","createSurface":surface}))
        .unwrap();
    let orders = panel.tree("main").unwrap().children;
    let first = &orders[0].children[0].children;
    let second = &orders[1].children[0].children;
    panel
        .edit_instance("main", &first[0].key, json!("for A"))
        .unwrap();
    assert!(panel.activate_instance("main", &first[1].key).is_ok());
    assert!(panel.activate_instance("main", &second[1].key).is_err());
    panel
        .edit_instance("main", &second[0].key, json!("for B"))
        .unwrap();
    assert!(panel.activate_instance("main", &first[1].key).is_err());
    assert_eq!(
        panel
            .activate_instance("main", &second[1].key)
            .unwrap()
            .unwrap()["action"]["context"]["input"],
        "for B"
    );
}

#[test]
fn sdk_delivery_preserves_input_after_every_patch() {
    let delivery: Value = serde_json::from_str(include_str!(
        "../../../../spec/fixtures/a2ui-v1/draft-delivery.json"
    ))
    .unwrap();
    for case in delivery["rows"].as_array().unwrap() {
        let Some(steps) = case["patches"].as_array() else {
            continue;
        };
        let mut panel = Panel::default();
        panel.apply(&json!({"version":"1.0","createSurface":{
            "surfaceId":"main","catalogId":BASIC_CATALOG,
            "dataModel":{"rows":case["before"]},
            "components":[
                {"id":"root","component":"Column","children":["editors","save"]},
                {"id":"editors","component":"List","children":{"componentId":"editor","path":"/rows"}},
                {"id":"editor","component":"TextField","label":"Name","value":{"@path":"name"}},
                {"id":"save","component":"Button","child":"label","action":{"event":{"name":"save","context":{"input":{"@path":"/rows"}}}}},
                {"id":"label","component":"Text","text":"Save"}]
        }})).unwrap();
        let tree = panel.tree("main").unwrap();
        panel
            .edit_instance("main", &tree.children[0].children[0].key, json!("Tea"))
            .unwrap();
        for step in steps {
            panel
                .apply(&patch(step[0].as_str().unwrap(), step[1].clone()))
                .unwrap();
            let save = panel.activate("main", "save").unwrap().unwrap();
            assert_eq!(
                save["action"]["context"]["input"][0]["name"], "Tea",
                "{case}"
            );
        }
    }
}

#[test]
fn a_hidden_template_redirect_discards_its_edit_before_confirmation() {
    let (_, surface) = ownership_fixture();
    let mut panel = Panel::default();
    panel
        .apply(&json!({"version":"1.0","createSurface":surface}))
        .unwrap();
    panel.edit("main", "field", json!("for A")).unwrap();
    let update = |components: Value| json!({"version":"1.0","updateComponents":{"surfaceId":"main","components":components}});
    panel.apply(&update(json!([
       {"id":"root","component":"Column","children":["confirm"]},
       {"id":"confirm","component":"Button","child":"label","action":{"event":{"name":"confirm","context":{"input":{"@path":"/selection"}}}}}
    ]))).unwrap();
    let input = |p: &Panel| {
        p.activate("main", "confirm").unwrap().unwrap()["action"]["context"]["input"].clone()
    };
    assert_eq!(input(&panel), "for A");
    panel
        .apply(&update(json!([
           {"id":"inner","component":"List","children":{"componentId":"row","path":"/other"}}
        ])))
        .unwrap();
    assert_eq!(input(&panel), "original");
}

#[test]
fn appending_a_local_row_keeps_the_first_rows_view() {
    let mut panel = Panel::default();
    panel.apply(&json!({"version":"1.0","createSurface":{
        "surfaceId":"main","catalogId":BASIC_CATALOG,"dataModel":{"items":["A"]},
        "components":[
            {"id":"root","component":"Column","children":["pick","list"]},
            {"id":"pick","component":"ChoicePicker","label":"Pick","value":{"@path":"/items"},"variant":"multipleSelection",
             "options":[{"label":"A","value":"A"},{"label":"B","value":"B"}]},
            {"id":"list","component":"List","children":{"componentId":"row","path":"/items"}},
            {"id":"row","component":"Column","children":["label"]},
            {"id":"label","component":"Text","text":{"@path":"."}}]
    }})).unwrap();
    let generation = |p: &Panel| p.tree("main").unwrap().children[1].children[0].view_generation;
    let first = generation(&panel);
    panel.edit("main", "pick", json!(["A", "B"])).unwrap();
    assert_eq!(generation(&panel), first);
    panel.edit("main", "pick", json!(["B"])).unwrap();
    assert_ne!(generation(&panel), first);
}

#[test]
fn only_a_changed_scalar_row_releases_its_other_edits() {
    let mut panel = Panel::default();
    panel.apply(&json!({"version":"1.0","createSurface":{
        "surfaceId":"main","catalogId":BASIC_CATALOG,"dataModel":{"items":["A"],"selection":"original"},
        "components":[
            {"id":"root","component":"Column","children":["list","outside","video"]},
            {"id":"outside","component":"TextField","label":"First","value":{"@path":"/items/0"}},
            {"id":"video","component":"Video","url":"https://example.test/static.webm"},
            {"id":"list","component":"List","children":{"componentId":"row","path":"/items"}},
            {"id":"row","component":"Column","children":["name","field","save"]},
            {"id":"name","component":"TextField","label":"Name","value":{"@path":"."}},
            {"id":"field","component":"TextField","label":"Value","value":{"@path":"/selection"}},
            {"id":"save","component":"Button","child":"label","action":{"event":{"name":"save","context":{"id":{"@path":"."},"input":{"@path":"/selection"}}}}},
            {"id":"label","component":"Text","text":"Save"}]
    }})).unwrap();
    panel.edit("main", "field", json!("for A")).unwrap();
    let start = panel.tree("main").unwrap();
    panel.apply(&patch("/other", json!(["unrelated"]))).unwrap();
    panel.apply(&patch("/other/0", json!("changed"))).unwrap();
    for (name, input) in [("A", "for A"), ("B", "original"), ("BC", "original")] {
        let before = panel.tree("main").unwrap();
        let previous = &before.children[0].children[0].children;
        panel
            .edit_instance("main", &previous[0].key, json!(name))
            .unwrap();
        let after = panel.tree("main").unwrap();
        let current = &after.children[0].children[0].children;
        assert_eq!(
            after.children[0].children[0].view_key(),
            start.children[0].children[0].view_key()
        );
        assert_eq!(after.children[2].view_key(), start.children[2].view_key());
        assert_eq!(
            panel.activate_instance("main", &previous[2].key).is_ok(),
            name == "A"
        );
        assert_eq!(
            current[0].view_key(),
            start.children[0].children[0].children[0].view_key()
        );
        assert_eq!(current[2].view_key() == previous[2].view_key(), name == "A");
        assert_eq!(
            panel.activate("main", "save").unwrap().unwrap()["action"]["context"],
            json!({"id":name,"input":input})
        );
    }
    let before = panel.tree("main").unwrap();
    panel.edit("main", "outside", json!("BCD")).unwrap();
    let after = panel.tree("main").unwrap();
    assert_eq!(after.children[1].view_key(), before.children[1].view_key());
    assert_eq!(after.children[1].props["value"], "BCD");
}

#[test]
fn an_unbound_field_keeps_the_entire_template_chain() {
    let (_, mut surface) = ownership_fixture();
    surface["dataModel"]["others"] = json!([{"id":"B"}]);
    let field = surface["components"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|c| c["id"] == "field")
        .unwrap();
    field["value"] = json!("original");
    let mut panel = Panel::default();
    panel
        .apply(&json!({"version":"1.0","createSurface":surface}))
        .unwrap();
    panel.edit("main", "field", json!("for A")).unwrap();
    for (path, expected) in [("/orders", "for A"), ("/others", "original")] {
        panel
            .apply(
                &json!({"version":"1.0","updateComponents":{"surfaceId":"main","components":[
                    {"id":"root","component":"List","children":{"componentId":"inner","path":path}}
                ]}}),
            )
            .unwrap();
        assert_eq!(
            panel.tree("main").unwrap().children[0].children[0].children[0].props["value"],
            expected
        );
    }
}

#[test]
fn hiding_one_of_two_editors_preserves_only_the_original_ownership() {
    let mut panel = Panel::default();
    let list = |id: &str, path: &str| json!({"id":id,"component":"List","children":{"componentId":"row","path":path}});
    let root = |children: Value| json!({"id":"root","component":"Column","children":children});
    let button = |id: &str| json!({"id":id,"component":"Button","child":"label","action":{"event":{"name":"save","context":{"input":{"@path":"/selection"}}}}});
    panel.apply(&json!({"version":"1.0","createSurface":{
        "surfaceId":"main","catalogId":BASIC_CATALOG,"dataModel":{"a":["A"],"b":["B"],"selection":"original"},
        "components":[root(json!(["a","b","confirm"])),list("a","/a"),list("b","/b"),
            {"id":"row","component":"Column","children":["field","save"]},
            {"id":"field","component":"TextField","label":"Value","value":{"@path":"/selection"}},
            button("save"),button("confirm"),{"id":"label","component":"Text","text":"Save"}]
    }})).unwrap();
    panel
        .edit_instance(
            "main",
            &panel.tree("main").unwrap().children[0].children[0].children[0].key,
            json!("for A"),
        )
        .unwrap();
    panel.apply(&json!({"version":"1.0","updateComponents":{"surfaceId":"main","components":[root(json!(["b","confirm"]))]}})).unwrap();
    assert_eq!(
        panel.activate("main", "confirm").unwrap().unwrap()["action"]["context"]["input"],
        "for A"
    );
    assert!(panel.activate("main", "save").is_err());
}

#[test]
fn map_rows_use_the_escaped_key_for_edits_and_the_display_index_for_actions() {
    let mut panel = Panel::default();
    panel.apply(&json!({"version":"1.0","createSurface":{
        "surfaceId":"main","catalogId":BASIC_CATALOG,"dataModel":{"items":{"a/b~c":"A","9":"B"}},
        "components":[
            {"id":"root","component":"List","children":{"componentId":"row","path":"/items"}},
            {"id":"row","component":"Column","children":["field","save"]},
            {"id":"field","component":"TextField","label":"Name","value":{"@path":"."}},
            {"id":"save","component":"Button","child":"label","action":{"event":{"name":"save","context":{"index":{"@call":"@index"},"input":{"@path":"."}}}}},
            {"id":"label","component":"Text","text":"Save"}]
    }})).unwrap();
    let rows = panel.tree("main").unwrap().children;
    assert_eq!(rows.len(), 2);
    for (index, row) in rows.iter().enumerate() {
        let context = &panel
            .activate_instance("main", &row.children[1].key)
            .unwrap()
            .unwrap()["action"]["context"];
        assert_eq!(context["index"], index);
        assert_eq!(context["input"], row.children[0].props["value"]);
    }
    let row = rows
        .iter()
        .find(|r| r.children[0].props["value"] == "A")
        .unwrap();
    panel.apply(&patch("/items/id", json!("new"))).unwrap();
    for (initial, value) in [("new", "temporary"), ("A", "draft")] {
        let rows = panel.tree("main").unwrap().children;
        let editor = rows
            .iter()
            .map(|r| &r.children[0])
            .find(|field| field.props["value"] == initial)
            .unwrap();
        panel
            .edit_instance("main", &editor.key, json!(value))
            .unwrap();
    }
    panel.apply(&patch("/items/id", json!("server"))).unwrap();
    panel.apply(&patch("/items/id", json!(null))).unwrap();
    panel.apply(&patch("/items/9", json!(null))).unwrap();
    let rows = panel.tree("main").unwrap().children;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].children[0].props["value"], "draft");
    assert_eq!(rows[0].children[0].view_key(), row.children[0].view_key());
    panel
        .apply(&patch("/items/a~1b~0c", json!("server")))
        .unwrap();
    assert_eq!(
        panel.tree("main").unwrap().children[0].children[0].props["value"],
        "server"
    );
    // The original list still owns this draft during confirmation.
    panel.edit("main", "field", json!("edited")).unwrap();
    panel.apply(&json!({"version":"1.0","updateComponents":{"surfaceId":"main","components":[
        {"id":"root","component":"Button","child":"label","action":{"event":{"name":"save","context":{"input":{"@path":"/items"}}}}}
    ]}})).unwrap();
    panel.apply(&patch("/items/id", json!("another"))).unwrap();
    assert_eq!(
        panel.action("main", "root").unwrap()["action"]["context"]["input"],
        json!({"a/b~c":"edited","id":"another"})
    );
}

#[test]
fn rolling_back_the_last_bound_edit_resets_only_replaced_local_rows() {
    for update in [
        patch("/groups/0/id", json!("B")),
        json!({"version":"1.0","updateComponents":{"surfaceId":"main","components":[
            {"id":"groups","component":"List","children":{"componentId":"pick","path":"/others"}}
        ]}}),
    ] {
        let mut panel = Panel::default();
        panel.apply(&json!({"version":"1.0","createSurface":{
        "surfaceId":"main","catalogId":BASIC_CATALOG,
        "dataModel":{"groups":[{"id":"A"}],"choices":["Red","Green"]},
        "components":[
            {"id":"root","component":"Column","children":["groups","list"]},
            {"id":"groups","component":"List","children":{"componentId":"pick","path":"/groups"}},
            {"id":"pick","component":"ChoicePicker","label":"Pick","value":{"@path":"/choices"},"variant":"multipleSelection",
             "options":[{"label":"Red","value":"Red"},{"label":"Blue","value":"Blue"},{"label":"Green","value":"Green"}]},
            {"id":"list","component":"List","children":{"componentId":"row","path":"/choices"}},
            {"id":"row","component":"Column","children":["label","note"]},
            {"id":"label","component":"Text","text":{"@path":"."}},
            {"id":"note","component":"TextField","label":"Note","value":""}]
    }})).unwrap();
        panel
            .edit("main", "pick", json!(["Blue", "Green"]))
            .unwrap();
        let rows = panel.tree("main").unwrap().children.remove(1).children;
        for row in &rows {
            panel
                .edit_instance(
                    "main",
                    &row.children[1].key,
                    row.children[0].props["text"].clone(),
                )
                .unwrap();
        }
        panel.apply(&update).unwrap();
        let rows = panel.tree("main").unwrap().children.remove(1).children;
        assert_eq!(rows[0].children[0].props["text"], "Red");
        assert_eq!(rows[0].children[1].props["value"], "");
        assert_eq!(rows[1].children[1].props["value"], "Green");
    }
}

#[test]
fn replacing_a_map_row_revokes_absolute_edits_for_both_pointer_spellings() {
    for path in ["/items/a~", "/items/a~0"] {
        let mut panel = Panel::default();
        panel.apply(&json!({"version":"1.0","createSurface":{
            "surfaceId":"main","catalogId":BASIC_CATALOG,
            "dataModel":{"items":{"a~":"A"},"selection":"original"},
            "components":[
                {"id":"root","component":"List","children":{"componentId":"field","path":"/items"}},
                {"id":"field","component":"TextField","label":"Name","value":{"@path":"/selection"}}]
        }})).unwrap();
        panel.edit("main", "field", json!("for A")).unwrap();
        panel.apply(&patch(path, json!("B"))).unwrap();
        assert_eq!(
            panel.tree("main").unwrap().children[0].props["value"],
            "original",
            "{path}"
        );
    }
}

#[test]
fn editing_a_maximum_length_relative_binding_uses_its_resolved_path() {
    for relative_bytes in [8191, 8192, 8193] {
        let prefix = ("x".repeat(1024) + "/").repeat(7);
        let path = prefix.clone() + &"x".repeat(relative_bytes - prefix.len());
        let expected = json!("saved");
        let mut panel = Panel::default();
        let result = panel.apply(&json!({"version":"1.0","createSurface":{
            "surfaceId":"main","catalogId":BASIC_CATALOG,
            "components":[
                {"id":"root","component":"Column","children":["field","save"]},
                {"id":"field","component":"TextField","label":"Name","value":{"@path":path}},
                {"id":"save","component":"Button","child":"label","action":{"event":{
                    "name":"save","context":{"input":{"@path":path}}}}},
                {"id":"label","component":"Text","text":"Save"}
            ]
        }}));
        if relative_bytes > 8192 {
            assert!(result.is_err());
        } else {
            result.unwrap();
            panel.edit("main", "field", expected.clone()).unwrap();
            assert_eq!(
                panel.action("main", "save").unwrap()["action"]["context"]["input"],
                expected
            );
        }
    }
}

#[test]
fn local_and_server_id_changes_retire_the_same_owner() {
    for local in [false, true] {
        let mut panel = Panel::default();
        panel.apply(&json!({"version":"1.0","createSurface":{
            "surfaceId":"main","catalogId":BASIC_CATALOG,
            "dataModel":{"groups":[{"id":"A"}],"ext":"initial"},
            "components":[
                {"component":"Column","id":"root","children":["list","writer","save"]},
                {"component":"List","id":"list","children":{"path":"/groups","componentId":"field"}},
                {"component":"TextField","id":"field","label":"External","value":{"@path":"/ext"}},
                {"component":"TextField","id":"writer","label":"Id","value":{"@path":"/groups/0/id"}},
                {"component":"Button","id":"save","child":"label","action":{"event":{"name":"save","context":{"input":{"@path":"/ext"}}}}},
                {"component":"Text","id":"label","text":"Save"}
            ]
        }})).unwrap();
        panel.edit("main", "field", json!("draft")).unwrap();
        if local {
            panel.edit("main", "writer", json!("B")).unwrap();
        } else {
            panel.apply(&patch("/groups/0/id", json!("B"))).unwrap();
        }
        assert_eq!(
            panel.action("main", "save").unwrap()["action"]["context"]["input"],
            "initial",
            "local={local}"
        );
    }
}

#[test]
fn local_and_server_ancestor_id_changes_retire_the_same_map() {
    for (local, new_parent_map) in [(false, false), (false, true), (true, false), (true, true)] {
        let mut panel = Panel::default();
        panel.apply(&json!({"version":"1.0","createSurface":{
            "surfaceId":"main","catalogId":BASIC_CATALOG,
            "dataModel":{"parent":{"id":"X","groups":[{}]},"labels":{"id":"A","ja":"initial"}},
            "components":[
                {"component":"Column","id":"root","children":["list","writer","field","save"]},
                {"component":"List","id":"list","children":{"path":"/parent/groups","componentId":"map"}},
                {"component":"List","id":"map","children":{"path":"/labels","componentId":"label"}},
                {"component":"TextField","id":"field","label":"External","value":{"@path":"/labels/ja"}},
                {"component":"TextField","id":"writer","label":"Id","value":{"@path":"/parent/id"}},
                {"component":"Button","id":"save","child":"label","action":{"event":{"name":"save","context":{"input":{"@path":"/labels"}}}}},
                {"component":"Text","id":"label","text":"Save"}
            ]
        }})).unwrap();
        panel
            .apply(
                &json!({"version":"1.0","updateComponents":{"surfaceId":"main","components":[
                    {"component":"Column","id":"root","children":["writer","field","save"]}
                ]}}),
            )
            .unwrap();
        if new_parent_map {
            panel.apply(&json!({"version":"1.0","updateComponents":{"surfaceId":"main","components":[
                {"component":"Column","id":"root","children":["writer","field","save","parentMap"]},
                {"component":"List","id":"parentMap","children":{"path":"/parent","componentId":"label"}}
            ]}})).unwrap();
        }
        if local {
            panel.edit("main", "writer", json!("Y")).unwrap();
        } else {
            panel.apply(&patch("/parent/id", json!("Y"))).unwrap();
        }
        panel.edit("main", "field", json!("draft")).unwrap();
        panel.apply(&patch("/labels/id", json!("B"))).unwrap();
        assert_eq!(
            panel.action("main", "save").unwrap()["action"]["context"]["input"],
            json!({"id":"B","ja":"initial"}),
            "local={local}"
        );
    }
}

#[test]
fn local_and_received_collisions_use_the_projected_siblings() {
    for (local, name, expected) in [
        (true, "A", "original"),
        (true, "D", "draft"),
        (false, "C", "original"),
        (false, "D", "draft"),
    ] {
        let mut panel = Panel::default();
        panel.apply(&json!({"version":"1.0","createSurface":{
            "surfaceId":"main","catalogId":BASIC_CATALOG,
            "dataModel":{"groups":[{"name":"A"},{"name":"B"}],"selection":"original"},
            "components":[
                {"id":"root","component":"Column","children":["groups","first","second","save"]},
                {"id":"groups","component":"List","children":{"path":"/groups","componentId":"field"}},
                {"id":"field","component":"TextField","label":"Selection","value":{"@path":"/selection"}},
                {"id":"first","component":"TextField","label":"First","value":{"@path":"/groups/0/name"}},
                {"id":"second","component":"TextField","label":"Second","value":{"@path":"/groups/1/name"}},
                {"id":"save","component":"Button","child":"label","action":{"event":{"name":"save","context":{"input":{"@path":"/selection"}}}}},
                {"id":"label","component":"Text","text":"Save"}
            ]
        }})).unwrap();
        if !local {
            panel.edit("main", "first", json!("C")).unwrap();
        }
        let first = &panel.tree("main").unwrap().children[0].children[0].key;
        panel.edit_instance("main", first, json!("draft")).unwrap();
        if local {
            panel.edit("main", "second", json!(name)).unwrap();
        } else {
            panel.apply(&patch("/groups/1/name", json!(name))).unwrap();
        }
        assert_eq!(
            panel.action("main", "save").unwrap()["action"]["context"]["input"],
            expected,
            "local={local}, name={name}"
        );
    }
}

#[test]
fn revoking_a_draft_rechecks_siblings_outside_the_server_write() {
    for trigger in ["server", "local", "picker", "rebind"] {
        let mut panel = Panel::default();
        let flags = if trigger == "picker" {
            json!(["X"])
        } else {
            json!([{"id":"X"}])
        };
        panel.apply(&json!({"version":"1.0","createSurface":{
        "surfaceId":"main","catalogId":BASIC_CATALOG,
        "dataModel":{"groups":[{"name":"A"},{"name":"B"}],"flags":flags,"boxes":[{}],"selection":"original"},
        "components":[
            {"id":"root","component":"Column","children":["flags","groups","second","save","boxes","picker"]},
            {"id":"boxes","component":"List","children":{"path":"/boxes","componentId":"identity"}},
            {"id":"identity","component":"TextField","label":"ID","value":{"@path":"/flags/0/id"}},
            {"id":"picker","component":"ChoicePicker","label":"Flags","variant":"multipleSelection",
              "options":[{"label":"X","value":"X"},{"label":"Y","value":"Y"}],"value":{"@path":"/flags"}},
            {"id":"flags","component":"List","children":{"path":"/flags","componentId":"first"}},
            {"id":"groups","component":"List","children":{"path":"/groups","componentId":"field"}},
            {"id":"first","component":"TextField","label":"First","value":{"@path":"/groups/0/name"}},
            {"id":"second","component":"TextField","label":"Second","value":{"@path":"/groups/1/name"}},
            {"id":"field","component":"TextField","label":"Selection","value":{"@path":"/selection"}},
            {"id":"save","component":"Button","child":"label","action":{"event":{"name":"save","context":{"input":{"@path":"/selection"}}}}},
            {"id":"label","component":"Text","text":"Save"}
        ]
    }})).unwrap();
        panel.edit("main", "first", json!("C")).unwrap();
        panel.edit("main", "second", json!("A")).unwrap();
        let second = &panel.tree("main").unwrap().children[1].children[1].key;
        panel.edit_instance("main", second, json!("draft")).unwrap();
        match trigger {
            "rebind" => panel.apply(&json!({"version":"1.0","updateComponents":{
                "surfaceId":"main","components":[
                    {"id":"flags","component":"List","children":{"path":"/boxes","componentId":"first"}}
                ]
            }})).unwrap(),
            "picker" => { panel.edit("main","picker",json!(["Y"])).unwrap(); },
            "local" => {panel.edit("main", "identity", json!("Y")).unwrap();},
            _ => panel.apply(&patch("/flags/0/id", json!("Y"))).unwrap(),
        }
        assert_eq!(
            panel.action("main", "save").unwrap()["action"]["context"]["input"],
            "original"
        );
    }
}

#[test]
fn a_projection_with_no_drafts_still_retires_ambiguous_template_owners() {
    for (sibling, expected) in [("A", "initial"), ("B", "draft")] {
        let mut panel = Panel::default();
        panel.apply(&json!({"version":"1.0","createSurface":{
            "surfaceId":"main","catalogId":BASIC_CATALOG,
            "dataModel":{"groups":[{"name":"A"},{"name":sibling}],"flags":[{"id":"X"}],
                         "labels":{"id":"L","ja":"initial"}},
            "components":[
                {"id":"root","component":"Column","children":["flags","groups","writer","save"]},
                {"id":"flags","component":"List","children":{"path":"/flags","componentId":"first"}},
                {"id":"groups","component":"List","children":{"path":"/groups","componentId":"labels"}},
                {"id":"labels","component":"List","children":{"path":"/labels","componentId":"label"}},
                {"id":"first","component":"TextField","label":"First","value":{"@path":"/groups/0/name"}},
                {"id":"writer","component":"TextField","label":"Label","value":{"@path":"/labels/ja"}},
                {"id":"save","component":"Button","child":"label","action":{"event":{"name":"save","context":{"input":{"@path":"/labels"}}}}},
                {"id":"label","component":"Text","text":"Save"}
            ]
        }})).unwrap();
        panel.edit("main", "first", json!("C")).unwrap();
        panel
            .apply(
                &json!({"version":"1.0","updateComponents":{"surfaceId":"main","components":[
                    {"id":"root","component":"Column","children":["writer","save"]}
                ]}}),
            )
            .unwrap();
        panel.apply(&patch("/flags/0/id", json!("Y"))).unwrap();
        panel.edit("main", "writer", json!("draft")).unwrap();
        panel.apply(&patch("/labels/id", json!("M"))).unwrap();
        assert_eq!(
            panel.action("main", "save").unwrap()["action"]["context"]["input"],
            json!({"id":"M","ja":expected})
        );
    }
}

#[test]
fn reactivating_a_draft_rechecks_its_visible_siblings() {
    for (sibling, expected) in [("C", "original"), ("D", "draft")] {
        let mut panel = Panel::default();
        panel.apply(&json!({"version":"1.0","createSurface":{
            "surfaceId":"main","catalogId":BASIC_CATALOG,
            "dataModel":{"groups":[{"name":"A"},{"name":"B"}],"flags":[{"id":"X"}],
                         "boxes":[{}],"selection":"original"},
            "components":[
                {"id":"root","component":"Column","children":["flags","groups","second","save","boxes"]},
                {"id":"flags","component":"List","children":{"path":"/flags","componentId":"first"}},
                {"id":"boxes","component":"List","children":{"path":"/boxes","componentId":"identity"}},
                {"id":"identity","component":"TextField","label":"ID","value":{"@path":"/flags/0/id"}},
                {"id":"groups","component":"List","children":{"path":"/groups","componentId":"field"}},
                {"id":"first","component":"TextField","label":"First","value":{"@path":"/groups/0/name"}},
                {"id":"second","component":"TextField","label":"Second","value":{"@path":"/groups/1/name"}},
                {"id":"field","component":"TextField","label":"Selection","value":{"@path":"/selection"}},
                {"id":"save","component":"Button","child":"label","action":{"event":{"name":"save","context":{
                    "input":{"@path":"/selection"},"groups":{"@path":"/groups"}}}}},
                {"id":"label","component":"Text","text":"Save"}
            ]
        }})).unwrap();
        let action = |p: &Panel| p.action("main", "save").unwrap()["action"]["context"].clone();
        panel.edit("main", "first", json!("C")).unwrap();
        panel.edit("main", "identity", json!("Y")).unwrap();
        assert_eq!(action(&panel)["groups"][0]["name"], "A");
        panel.edit("main", "second", json!(sibling)).unwrap();
        let field = &panel.tree("main").unwrap().children[1].children[1].key;
        panel.edit_instance("main", field, json!("draft")).unwrap();
        assert_eq!(action(&panel)["input"], "draft");
        panel.apply(&patch("/flags/0/id", json!("X"))).unwrap();
        assert_eq!(action(&panel)["input"], expected);
        if sibling == "D" {
            assert_eq!(action(&panel)["groups"], json!([{"name":"C"},{"name":"D"}]));
        }
    }
}

#[test]
fn displayed_rows_own_edits_when_a_provider_is_hidden_or_restored() {
    for (initial, target, temporary) in [
        (json!(["Red"]), "/choices/0", "Blue"),
        (json!([null]), "/choices/0/name", "Blue"),
        (json!([{"id":"A"}]), "/choices/0/id", "B"),
        (json!({"A":null}), "/choices/A/id", "X"),
    ] {
        let mut panel = Panel::default();
        panel.apply(&json!({"version":"1.0","createSurface":{
            "surfaceId":"main","catalogId":BASIC_CATALOG,
            "dataModel":{"choices":initial,"flags":[{"id":"X"}],"boxes":[{}],"selection":"original"},
            "components":[
                {"id":"root","component":"Column","children":["flags","choices","boxes","save"]},
                {"id":"flags","component":"List","children":{"path":"/flags","componentId":"provider"}},
                {"id":"boxes","component":"List","children":{"path":"/boxes","componentId":"identity"}},
                {"id":"identity","component":"TextField","label":"ID","value":{"@path":"/flags/0/id"}},
                {"id":"choices","component":"List","children":{"path":"/choices","componentId":"row"}},
                {"id":"row","component":"Column","children":if initial.is_object(){json!(["provider","field"])}else{json!(["field"])}},
                {"id":"provider","component":"TextField","label":"First","value":{"@path":target}},
                {"id":"field","component":"TextField","label":"Selection","value":{"@path":"/selection"}},
                {"id":"save","component":"Button","child":"label","action":{"event":{"name":"save","context":{
                    "input":{"@path":"/selection"},"choices":{"@path":"/choices"}}}}},
                {"id":"label","component":"Text","text":"Save"}
            ]
        }})).unwrap();
        let action = |p: &Panel| p.action("main", "save").unwrap()["action"]["context"].clone();
        if initial.is_object() {
            let key = panel.tree("main").unwrap().children[1].children[0].children[0]
                .key
                .clone();
            panel.edit_instance("main", &key, json!(temporary)).unwrap();
            panel.edit("main", "field", json!("memo")).unwrap();
            for _ in 0..2 {
                panel.apply(&patch(target, json!(temporary))).unwrap();
                assert_eq!(action(&panel)["input"], "memo");
            }
            panel.apply(&patch(target, json!("different"))).unwrap();
            assert_eq!(action(&panel)["input"], "original");
            continue;
        }
        panel.edit("main", "provider", json!(temporary)).unwrap();
        if initial[0].is_string() {
            panel.edit("main", "field", json!("for Blue")).unwrap();
        }
        panel.edit("main", "identity", json!("Y")).unwrap();
        assert_eq!(action(&panel)["choices"], initial);
        assert_eq!(action(&panel)["input"], "original");
        panel.edit("main", "field", json!("draft")).unwrap();
        assert_eq!(action(&panel)["input"], "draft");
        panel.apply(&patch("/flags/0/id", json!("X"))).unwrap();
        assert_eq!(action(&panel)["input"], "original");
        assert_ne!(action(&panel)["choices"], initial);
    }
}

#[test]
fn a_suspended_row_keeps_its_own_value_and_confirmed_literal_fields() {
    for named in [false, true] {
        let mut panel = Panel::default();
        let row = if named { "/groups/A" } else { "/groups/0" };
        panel.apply(&json!({"version":"1.0","createSurface":{
            "surfaceId":"main","catalogId":BASIC_CATALOG,
            "dataModel":{"groups":if named {json!({"A":null})}else{json!([{"id":"X","choices":["Red"]}])},"flags":[{"id":"F"}]},
            "components":[
                {"id":"root","component":"Column","children":["groups","flags","save"]},
                {"id":"flags","component":"List","children":{"path":"/flags","componentId":"identity"}},
                {"id":"identity","component":"TextField","label":"ID","value":{"@path":format!("{row}/id")}},
                {"id":"groups","component":"List","children":{"path":"/groups","componentId":"row"}},
                {"id":"row","component":"Column","children":["local","id","choices"]},
                {"id":"local","component":"TextField","label":"Local","value":"initial"},
                {"id":"id","component":"TextField","label":"Row ID","value":{"@path":"id"}},
                {"id":"choices","component":"List","children":{"path":"choices","componentId":"choice"}},
                {"id":"choice","component":"TextField","label":"Choice","value":{"@path":"/groups/0/choices/0"}},
                {"id":"save","component":"Button","child":"label","action":{"event":{"name":"save","context":{"input":{"@path":"/groups/0/choices/0"}}}}},
                {"id":"label","component":"Text","text":"Save"}
            ]
        }})).unwrap();
        let read = |p: &Panel| {
            if named {
                p.tree("main").unwrap().children[0].children[0].children[0].props["value"].clone()
            } else {
                p.action("main", "save").unwrap()["action"]["context"]["input"].clone()
            }
        };
        if named {
            panel.edit("main", "id", json!("X")).unwrap();
            panel.edit("main", "local", json!("Blue")).unwrap();
            panel.apply(&patch("/groups/A/id", json!("X"))).unwrap();
        } else {
            panel.edit("main", "choice", json!("Blue")).unwrap();
        }
        assert_eq!(read(&panel), "Blue");
        panel.edit("main", "identity", json!("Y")).unwrap();
        assert_eq!(read(&panel), if named { "initial" } else { "Red" });
        panel.edit("main", "identity", json!("X")).unwrap();
        assert_eq!(read(&panel), "Blue");
    }
}
