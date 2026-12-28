use omochi_renderer_core::{BASIC_CATALOG, Panel, TextStyle, component_text_runs};
use serde_json::{Value, json};

fn create(components: Value, data: Value) -> Value {
    json!({"version":"1.0","createSurface":{
        "surfaceId":"main", "catalogId": BASIC_CATALOG, "components": components, "dataModel":data
    }})
}

fn update(components: Value) -> Value {
    json!({"version":"1.0","updateComponents":{"surfaceId":"main","components":components}})
}

#[test]
fn shared_list_style_and_reference_fixtures_render_each_index() {
    let catalog: Value = serde_json::from_str(include_str!(
        "../../../../spec/fixtures/a2ui-v1/catalog.json"
    ))
    .unwrap();
    let basic: Value =
        serde_json::from_str(include_str!("../../../../spec/fixtures/a2ui-v1/basic.json")).unwrap();
    let mut panel = Panel::default();
    panel
        .apply(&create(
            catalog[0]["expected"].clone(),
            json!({"items":[{"name":"Tea", "delta":2}, {"name":"Cake", "delta":5}]}),
        ))
        .unwrap();
    let list = panel.tree("main").unwrap();
    assert_eq!(list.props["listStyle"], "ordered");
    assert_eq!(list.list_marker(0).as_deref(), Some("1."));
    assert_eq!(list.list_marker(1).as_deref(), Some("2."));
    assert_eq!(list.children[0].props["text"], "Tea");
    assert_eq!(list.children[1].props["variant"], "h2");

    panel
        .apply(&update(basic["expectedReferences"].clone()))
        .unwrap();
    let tree = panel.tree("main").unwrap();
    let rows = &tree.children.last().unwrap().children;
    assert_eq!(rows[0].props["value"], 0);
    assert_eq!(rows[1].props["value"], 1);
    let slider = |args: Value| {
        update(json!([{
            "id":"x73", "component":"Slider", "max":100,
            "value":{"@call":"@index", "args":args}
        }]))
    };
    panel
        .apply(&slider(json!({"offset":{"@path":"delta"}})))
        .unwrap();
    for invalid in [json!({"offset":"oops"}), json!({"extra":true})] {
        assert!(panel.apply(&slider(invalid)).is_err());
    }
    let tree = panel.tree("main").unwrap();
    let rows = &tree.children.last().unwrap().children;
    assert_eq!(rows[0].props["value"], 2);
    assert_eq!(rows[1].props["value"], 6);
}

#[test]
fn text_field_requires_value_and_accepts_placeholder_in_create_and_update() {
    let mut panel = Panel::default();
    let missing = json!([{"id":"root","component":"TextField","label":"Name"}]);
    assert!(panel.apply(&create(missing.clone(), json!({}))).is_err());
    assert!(panel.surface_ids().is_empty());
    let field = |placeholder: Value| {
        json!([{
            "id":"root","component":"TextField","label":"Name","value":"","placeholder":placeholder
        }])
    };
    panel
        .apply(&create(
            field(json!("Type your name")),
            json!({"hint":"Name here"}),
        ))
        .unwrap();
    assert_eq!(
        panel.tree("main").unwrap().props["placeholder"],
        "Type your name"
    );
    panel
        .apply(&update(field(json!({"@path":"/hint"}))))
        .unwrap();
    assert!(panel.apply(&update(missing)).is_err());
    assert!(panel.apply(&update(field(json!(12)))).is_err());
    assert_eq!(
        panel.tree("main").unwrap().props["placeholder"],
        "Name here"
    );
}

#[test]
fn array_length_and_logical_checks_consume_structured_validation_results() {
    let mut panel = Panel::default();
    let message = |picks: Value| {
        json!([
            {"id":"root","component":"Button","child":"label",
                "action":{"event":{"name":"submit","context":{
                    "input":{"@call":"required","args":{"value":"text"}},
                    "empty":{"@call":"required","args":{"value":""}}
                }}},
                "@checks":[
                    {"condition":{"@call":"length","args":{"value":picks,"min":1,"max":1}}},
                    {"condition":{"@call":"and","args":{"values":[{"@path":"/verdict"},true]}}},
                    {"condition":{"@call":"or","args":{"values":[false,{"@path":"/verdict"}]}}},
                    {"condition":{"@call":"not","args":{"value":{"@call":"required","args":{"value":""}}}}}
                ]},
            {"id":"label","component":"Text","text":"Submit"}
        ])
    };
    panel
        .apply(&create(
            message(json!(["A"])),
            json!({"picks":["B"],"verdict":{"valid":true}}),
        ))
        .unwrap();
    let context = panel.action("main", "root").unwrap()["action"]["context"].clone();
    assert_eq!(context["input"], json!({"valid":true}));
    assert_eq!(
        context["empty"],
        json!({"valid":false,"message":"This field is required."})
    );
    panel
        .apply(&update(message(json!({"@path":"/picks"}))))
        .unwrap();
    assert!(panel.can_activate("main", "root"));
    for picks in [json!([]), json!(["A", "B"])] {
        panel.apply(&update(message(picks))).unwrap();
        assert!(!panel.can_activate("main", "root"));
    }
    panel.apply(&update(message(json!(["C"])))).unwrap();
    panel.apply(&json!({"version":"1.0","updateDataModel":{"surfaceId":"main","path":"/verdict","value":{"valid":false}}})).unwrap();
    assert!(!panel.can_activate("main", "root"));
}

#[test]
fn slider_edits_snap_to_the_current_divisions_on_local_and_bound_values() {
    let mut panel = Panel::default();
    let initial = json!([{"id":"root","component":"Slider","max":100,"value":20,"steps":5}]);
    panel
        .apply(&create(initial, json!({"amount":0.5})))
        .unwrap();
    assert_eq!(panel.tree("main").unwrap().props["value"], 20);
    panel.edit("main", "root", json!(53)).unwrap();
    assert_eq!(
        panel.tree("main").unwrap().props["value"].as_f64(),
        Some(60.)
    );
    let controls = |steps: Value| {
        json!([
            {"id":"root","component":"Column","children":["slider","send"]},
            {"id":"slider","component":"Slider","min":0.25,"max":1.25,"value":{"@path":"/amount"},"steps":steps},
            {"id":"send","component":"Button","child":"label","action":{"event":{"name":"send",
                 "context":{"amount":{"@path":"/amount"}}}}},
            {"id":"label","component":"Text","text":"Save"}
        ])
    };
    panel.apply(&update(controls(json!(4)))).unwrap();
    for invalid in [json!(0), json!(-1), json!(1.5), json!("5")] {
        assert!(panel.apply(&update(controls(invalid))).is_err());
    }
    let slider = &panel.tree("main").unwrap().children[0];
    assert_eq!(slider.props["steps"], 4);
    assert_eq!(slider.props["value"], 0.5);
    assert!(
        panel
            .edit_instance("main", &slider.key, json!(1.3))
            .is_err()
    );
    for (input, expected) in [(0.26, 0.25), (0.65, 0.75), (1.24, 1.25)] {
        panel
            .edit_instance("main", &slider.key, json!(input))
            .unwrap();
        assert_eq!(
            panel.action("main", "send").unwrap()["action"]["context"]["amount"],
            expected
        );
    }
    panel.apply(&update(controls(json!(1)))).unwrap();
    panel.edit("main", "slider", json!(0.65)).unwrap();
    assert_eq!(panel.tree("main").unwrap().children[0].props["value"], 0.25);

    panel
        .apply(&update(json!([{
            "id":"root","component":"Slider","min":-1e308,"max":1e308,"value":0,"steps":2
        }])))
        .unwrap();
    panel.edit("main", "root", json!(1e307)).unwrap();
    assert_eq!(panel.tree("main").unwrap().props["value"], 0.0);
}

#[test]
fn context_names_are_opaque_while_values_are_expressions() {
    let mut panel = Panel::default();
    panel
        .apply(&create(
            json!([
                {"id":"root","component":"Button","child":"label",
                    "action":{"event":{"name":"run","context":{
                        "@call":"formatString","amount":{"@path":"/status"},"@@id":"tag",
                        "path":"ordinary","call":"literal","catalogId":BASIC_CATALOG,
                        "obj":{"@@id":"nested","path":"sample"}
                    }}}},
                {"id":"label","component":"Text","text":"Run"}
            ]),
            json!({"status":"Ready"}),
        ))
        .unwrap();
    assert_eq!(
        panel.action("main", "root").unwrap()["action"]["context"],
        json!({
            "@call":"formatString","amount":"Ready","@@id":"tag",
            "path":"ordinary","call":"literal","catalogId":BASIC_CATALOG,
            "obj":{"@id":"nested","path":"sample"}
        })
    );
}

#[test]
fn check_arguments_can_be_literal_objects_with_path_or_call_keys() {
    for value in [
        json!({"path":"sample"}),
        json!({"path":"sample","size":45}),
        json!({"call":"sample"}),
    ] {
        let mut panel = Panel::default();
        panel
            .apply(&create(
                json!([
                    {"id":"root","component":"Button","child":"label",
                        "@checks":[{"condition":{"@call":"required","args":{"value":value}}}],
                        "action":{"event":{"name":"send"}}},
                    {"id":"label","component":"Text","text":"Send"}
                ]),
                json!({}),
            ))
            .unwrap();
        assert!(panel.can_activate("main", "root"), "{value}");
    }
}

#[test]
fn shared_web_regex_checks_agree_in_field_and_button() {
    let catalog: Vec<Value> = serde_json::from_str(include_str!(
        "../../../../spec/fixtures/a2ui-v1/catalog.json"
    ))
    .unwrap();
    for (pattern, pass, fail) in [
        (r"^\d+[a-z]+$", "123abc", "１２３abc"),
        ("^[--0]+$", "/", "1"),
        ("^[^--0]+$", "1", "/"),
        ("^.{1,32768}$", "ABC", ""),
        ("^.{1,32768}$", "ABC", "A\rB"),
        ("^.{1,32768}$", "ABC", "A\nB"),
        ("^.{1,32768}$", "ABC", "A\u{2028}B"),
        ("^.{1,32768}$", "ABC", "A\u{2029}B"),
    ] {
        let mut field = catalog
            .iter()
            .find(|case| {
                case["patterns"]
                    .as_array()
                    .is_some_and(|patterns| patterns.contains(&json!(pattern)))
            })
            .unwrap()["expected"][0]
            .clone();
        field["@checks"][0]["condition"]["args"]["pattern"] = json!(pattern);
        field["id"] = json!("field");
        let mut panel = Panel::default();
        panel
            .apply(&create(
                json!([
                    {"id":"root","component":"Column","children":["field","send"]},
                    field,
                    {"id":"send","component":"Button","child":"label","@checks":field["@checks"],
                        "action":{"event":{"name":"send"}}},
                    {"id":"label","component":"Text","text":"Send"}
                ]),
                json!({"input":"","name":""}),
            ))
            .unwrap();
        for (input, valid) in [(pass, true), (fail, false)] {
            panel.edit("main", "field", json!(input)).unwrap();
            assert_eq!(
                panel.tree("main").unwrap().children[0].errors.is_empty(),
                valid,
                "{pattern}: {input}"
            );
            assert_eq!(
                panel.can_activate("main", "send"),
                valid,
                "{pattern}: {input}"
            );
        }
    }
}

#[test]
fn word_boundaries_are_ascii_and_invalid_updates_preserve_the_previous_check() {
    let button = |pattern: &str| {
        json!({
            "id":"root","component":"Button","child":"label","action":{"event":{"name":"go"}},
            "@checks":[{"condition":{"@call":"regex","args":{"value":"ABC日本","pattern":pattern}}}]
        })
    };
    let mut panel = Panel::default();
    panel
        .apply(&create(
            json!([
                button(r"^\w+\b"), {"id":"label","component":"Text","text":"Go"}
            ]),
            json!({}),
        ))
        .unwrap();
    assert!(panel.can_activate("main", "root"));
    for invalid in ["(", r"[\d-\s]", "(?<=x)y"] {
        assert!(panel.apply(&update(json!([button(invalid)]))).is_err());
        assert!(panel.can_activate("main", "root"));
    }
    panel.apply(&update(json!([button(r"^ABC\B")]))).unwrap();
    assert!(!panel.can_activate("main", "root"));
    assert_eq!(
        panel.tree("main").unwrap().errors[0],
        "Value does not match required pattern."
    );
}

#[test]
fn trailing_slashes_and_current_row_are_shared_by_reads_edits_and_actions() {
    for (path, data) in [
        ("/name/", json!({"name":"Initial"})),
        (
            "/person//name",
            json!({"person":{"name":"Initial","":{"name":"old"}}}),
        ),
        ("//person///name//", json!({"person":{"name":"Initial"}})),
        (".", json!({"items":["Initial"]})),
        ("./", json!({".":"Initial"})),
    ] {
        let mut panel = Panel::default();
        let input = json!({"@path":path});
        let children = if path == "." {
            json!({"componentId":"row","path":"//items/"})
        } else {
            json!(["row"])
        };
        panel.apply(&create(json!([
            {"id":"root","component":"Column","children":children},
            {"id":"row","component":"Column","children":["field","send"]},
            {"id":"field","component":"TextField","label":"Name","value":input},
            {"id":"send","component":"Button","child":"label","action":{"event":{"name":"go","context":{"input":input}}}},
            {"id":"label","component":"Text","text":"Go"}
        ]), data)).unwrap();
        let tree = panel.tree("main").unwrap();
        let row = &tree.children[0];
        assert_eq!(row.children[0].props["value"], "Initial");
        panel
            .edit_instance("main", &row.children[0].key, json!("edited"))
            .unwrap();
        // A write to "." replaces the row. Only its current button may send.
        let updated = panel.tree("main").unwrap();
        let button = &updated.children[0].children[1];
        assert_eq!(button.key == row.children[1].key, path != ".");
        let event = panel
            .activate_instance("main", &button.key)
            .unwrap()
            .unwrap();
        assert_eq!(event["action"]["context"]["input"], "edited");
    }
}

#[test]
fn missing_required_field_still_shows_a_validation_message() {
    let mut panel = Panel::default();
    let value = json!({"@path":"/name"});
    panel
        .apply(&create(
            json!([
                {"id":"root","component":"TextField","label":"Name","value":value,
                 "@checks":[{"condition":{"@call":"required","args":{"value":value}}}]}
            ]),
            json!({}),
        ))
        .unwrap();
    assert_eq!(
        panel.tree("main").unwrap().errors,
        ["This field is required."]
    );
    panel.edit("main", "root", json!("Ada")).unwrap();
    assert!(panel.tree("main").unwrap().errors.is_empty());
}

#[test]
fn failed_summary_calls_block_actions_but_missing_summary_bindings_are_optional() {
    let index = json!({"@call":"@index","args":{"offset":{"@path":"offset"}}});
    for summary in [
        json!({"@call":"formatNumber","args":{"value":index}}),
        json!({"@path":"label"}),
    ] {
        let mut panel = Panel::default();
        panel.apply(&create(json!([
            {"id":"root","component":"List","children":{"componentId":"row","path":"/items"}},
            {"id":"row","component":"Button","child":"label","action":{"event":{
                "name":"go","context":{"input":7},"userMessage":summary
            }}},
            {"id":"label","component":"Text","text":"Go"}
        ]), json!({"items":[{},{"offset":2,"label":"ok"}]}))).unwrap();
        let tree = panel.tree("main").unwrap();
        let missing = &tree.children[0].key;
        if summary.get("@call").is_some() {
            assert!(!panel.can_activate("main", missing));
            assert!(panel.activate_instance("main", missing).is_err());
        } else {
            let event = panel.activate_instance("main", missing).unwrap().unwrap();
            assert!(event["action"].get("userMessage").is_none());
        }
        let event = panel
            .activate_instance("main", &tree.children[1].key)
            .unwrap()
            .unwrap();
        assert!(event["action"]["userMessage"].is_string());
        assert_eq!(event["action"]["context"]["input"], 7);
    }
}

#[test]
fn required_propagates_nested_evaluation_errors_and_accepts_resolved_empty_values() {
    let mut panel = Panel::default();
    let index = json!({"@call":"@index","args":{"offset":{"@path":"offset"}}});
    let required = |value: Value| json!({"@call":"required","args":{"value":value}});
    panel.apply(&create(json!([
        {"id":"root","component":"List","children":{"componentId":"row","path":"/items"}},
        {"id":"row","component":"Button","child":"label","action":{"event":{"name":"go","context":{
            "input":required(index), "empty":required(json!({"@path":"name"}))
        }}}},
        {"id":"label","component":"Text","text":"Go"}
    ]), json!({"items":[{"name":""},{"name":"","offset":-1}]}))).unwrap();
    let tree = panel.tree("main").unwrap();
    let missing = &tree.children[0].key;
    assert!(!panel.can_activate("main", missing));
    assert!(panel.activate_instance("main", missing).is_err());
    let event = panel
        .activate_instance("main", &tree.children[1].key)
        .unwrap()
        .unwrap();
    let context = &event["action"]["context"];
    assert_eq!(context["input"], json!({"valid":true}));
    assert_eq!(
        context["empty"],
        json!({"valid":false,"message":"This field is required."})
    );
}

#[test]
fn index_use_follows_the_updated_graph_even_for_unchanged_buttons() {
    let mut panel = Panel::default();
    let list = |children: Value| json!({"id":"root","component":"List","children":children});
    let template = list(json!({"componentId":"go","path":"/items"}));
    let button = json!({"id":"go","component":"Button","child":"text","action":{"event":{
        "name":"pick","context":{"input":{"@call":"@index"}}
    }}});
    let label = json!({"id":"text","component":"Text","text":"Pick"});
    panel
        .apply(&create(
            json!([template, button, label]),
            json!({"items":[{}]}),
        ))
        .unwrap();
    let key = &panel.tree("main").unwrap().children[0].key;
    let direct = list(json!(["go"]));
    assert!(panel.apply(&update(json!([direct]))).is_err());
    let event = panel.activate_instance("main", key).unwrap().unwrap();
    assert_eq!(event["action"]["context"]["input"], 0);
    // Validate the final batch. Literal context field names are not calls.
    let mut fixed = button;
    fixed["action"]["event"]["context"] = json!({"call":"@index","input":4});
    panel.apply(&update(json!([direct, fixed]))).unwrap();
    assert_eq!(
        panel.action("main", "go").unwrap()["action"]["context"]["input"],
        4
    );
}

#[test]
fn blank_numeric_summary_is_optional_but_unresolved_arguments_block_actions() {
    let mut panel = Panel::default();
    let amount = json!({"@path":"/amount"});
    let summary = json!({"@call":"formatNumber","args":{"value":amount}});
    panel
        .apply(&create(
            json!([
                {"id":"root","component":"Button","child":"label","action":{"event":{
                    "name":"go","userMessage":summary,"context":{"input":42}
                }}},
                {"id":"label","component":"Text","text":"go"}
            ]),
            json!({}),
        ))
        .unwrap();
    assert!(panel.action("main", "root").is_none());
    for (value, expected) in [(json!(""), None), (json!(123), Some(json!("123")))] {
        panel.apply(&json!({"version":"1.0","updateDataModel":{"surfaceId":"main","path":"/amount","value":value}})).unwrap();
        let event = panel.action("main", "root").unwrap();
        assert_eq!(event["action"]["context"]["input"], 42);
        assert_eq!(event["action"].get("userMessage"), expected.as_ref());
    }
}

#[test]
fn grouping_consumes_structured_checks_and_defaults_to_enabled() {
    let mut panel = Panel::default();
    panel.set_locale("en-US").unwrap();
    let grouping = json!({"@call":"required","args":{"value":{"@path":"/name"}}});
    panel.apply(&create(json!([
        {"id":"root","component":"Button","child":"label","action":{"event":{"name":"go","context":{
            "input":{"@call":"formatNumber","args":{"value":1234,"grouping":grouping}},
            "fallback":{"@call":"formatNumber","args":{"value":1234}}
        }}}},
        {"id":"label","component":"Text","text":"go"}
    ]),json!({"name":""}))).unwrap();
    let event = panel.action("main", "root").unwrap();
    assert_eq!(
        event["action"]["context"],
        json!({"input":"1234","fallback":"1,234"})
    );
    panel.apply(&json!({"version":"1.0","updateDataModel":{"surfaceId":"main","path":"/name","value":"Alice"}})).unwrap();
    assert_eq!(
        panel.action("main", "root").unwrap()["action"]["context"]["input"],
        "1,234"
    );
}

#[test]
fn iso_summary_uses_the_instant_in_utc_with_milliseconds() {
    let mut panel = Panel::default();
    panel.apply(&create(json!([
        {"id":"root","component":"Button","child":"label","action":{"event":{
            "name":"go","userMessage":{"@call":"formatDate","args":{"value":{"@path":"/stamp"},"format":"ISO"}},
            "context":{"input":42}
        }}},
        {"id":"label","component":"Text","text":"go"}
    ]),json!({}))).unwrap();
    assert!(panel.action("main", "root").is_none());
    for (raw, expected) in [
        ("2026-12-22T12:00:00+09:00", "2026-12-22T03:00:00.000Z"),
        ("2026-12-22T23:30:45.9876-02:00", "2026-12-23T01:30:45.987Z"),
        ("2026-12-22T12:00", "2026-12-22T12:00:00.000Z"),
        ("2026-12-22", "2026-12-22T00:00:00.000Z"),
    ] {
        panel.apply(&json!({"version":"1.0","updateDataModel":{"surfaceId":"main","path":"/stamp","value":raw}})).unwrap();
        let event = panel.action("main", "root").unwrap();
        assert_eq!(event["action"]["context"]["input"], 42);
        assert_eq!(event["action"]["userMessage"], expected);
    }
}

#[test]
fn text_amounts_round_ties_away_from_zero_for_currency_and_numbers() {
    let mut panel = Panel::default();
    panel.set_locale("en-US").unwrap();
    let value = json!({"@path":"/value"});
    panel.apply(&create(json!([
        {"id":"root","component":"Button","child":"label","action":{"event":{"name":"go","context":{
            "money":{"@call":"formatCurrency","args":{"value":value,"currency":"USD","decimals":2}},
            "defaultMoney":{"@call":"formatCurrency","args":{"value":value,"currency":"USD"}},
            "integer":{"@call":"formatNumber","args":{"value":value,"decimals":0}}
        }}}},
        {"id":"label","component":"Text","text":"Go"}
    ]),json!({}))).unwrap();
    for (raw, money, integer) in [
        ("3.145", "$3.15", "3"),
        ("-3.145", "-$3.15", "-3"),
        ("2.5", "$2.50", "3"),
        ("-2.5", "-$2.50", "-3"),
        ("3.144", "$3.14", "3"),
    ] {
        panel.apply(&json!({"version":"1.0","updateDataModel":{"surfaceId":"main","path":"/value","value":raw}})).unwrap();
        let event = panel.action("main", "root").unwrap();
        let context = &event["action"]["context"];
        assert_eq!(context["money"], money);
        assert_eq!(context["defaultMoney"], money);
        assert_eq!(context["integer"], integer);
    }
}

#[test]
fn numeric_text_field_edits_supply_index_and_currency_without_changing_context_types() {
    let mut panel = Panel::default();
    panel.set_locale("en-US").unwrap();
    let value = json!({"@path":"/offset"});
    let index = json!({"@call":"@index","args":{"offset":value}});
    let money = json!({"@call":"formatCurrency","args":{"value":value,"currency":"USD"}});
    panel.apply(&create(json!([
        {"id":"root","component":"Column","children":["offset","list"]},
        {"id":"offset","component":"TextField","label":"Offset","variant":"number","value":value},
        {"id":"list","component":"List","children":{"componentId":"row","path":"/items"}},
        {"id":"row","component":"Button","child":"label","action":{"event":{"name":"go","context":{"input":index,"money":money,"raw":value}}}},
        {"id":"label","component":"Text","text":{"@call":"formatNumber","args":{"value":index}}}
    ]),json!({"items":[1,2],"offset":1}))).unwrap();
    panel.edit("main", "offset", json!("2")).unwrap();
    let tree = panel.tree("main").unwrap();
    for (position, row) in tree.children[1].children.iter().enumerate() {
        assert_eq!(row.children[0].props["text"], (position + 2).to_string());
        let event = panel.activate_instance("main", &row.key).unwrap().unwrap();
        assert_eq!(event["action"]["context"]["input"], position + 2);
        assert_eq!(event["action"]["context"]["raw"], "2");
    }
    let key = &tree.children[1].children[0].key;
    panel.edit("main", "offset", json!("1234.5")).unwrap();
    let event = panel.activate_instance("main", key).unwrap().unwrap();
    assert_eq!(event["action"]["context"]["money"], "$1,234.50");
    for bad in ["NaN", "Infinity", "bad"] {
        panel.edit("main", "offset", json!(bad)).unwrap();
        assert!(!panel.can_activate("main", key));
    }
}

#[test]
fn only_errors_block_an_action() {
    for severity in [Some("warning"), Some("info"), Some("error"), None] {
        let mut panel = Panel::default();
        let mut status = json!({"valid":false,"message":"Check"});
        if let Some(level) = severity {
            status["severity"] = json!(level);
        }
        panel.apply(&create(json!([
            {"id":"root","component":"Button","child":"label","action":{"event":{"name":"go"}},
             "@checks":[{"condition":{"@path":"/status"}}]},
            {"id":"label","component":"Text","text":"Go"}
        ]),json!({"status":status}))).unwrap();
        let notice = matches!(severity, Some("warning" | "info"));
        let tree = panel.tree("main").unwrap();
        assert_eq!(tree.enabled, notice);
        assert_eq!(panel.action("main", "root").is_some(), notice);
        if notice {
            assert!(tree.errors.is_empty());
            assert_eq!(
                serde_json::to_value(tree).unwrap()["notices"][0],
                json!({"message":"Check","severity":severity})
            );
        } else {
            assert_eq!(tree.errors, ["Check"]);
        }
    }
}

#[test]
fn removed_basic_attributes_cannot_replace_an_existing_view() {
    let mut panel = Panel::default();
    panel.apply(&create(json!([
        {"id":"root","component":"Text","text":"Kept","@metadata":{"extensions":{"omochiHeading":"h2"}}}
    ]),json!({}))).unwrap();
    for invalid in [
        json!({"id":"root","component":"Text","text":"Invalid","variant":"h1"}),
        json!({"id":"root","component":"TextField","label":"Input","value":"","validationRegexp":"^a$"}),
    ] {
        assert!(panel.apply(&update(json!([invalid]))).is_err(), "{invalid}");
        let tree = panel.tree("main").unwrap();
        assert_eq!(tree.props["text"], "Kept");
        assert_eq!(tree.props["variant"], "h2");
    }
}

#[test]
fn decimal_slider_ticks_preserve_an_inclusive_maximum() {
    let mut panel = Panel::default();
    let amount = json!({"@path":"/amount"});
    panel
        .apply(&create(
            json!([
                {"id":"root","component":"Column","children":["slider","send"]},
                {"id":"slider","component":"Slider","min":0.1,"max":0.5,"steps":4,"value":amount},
                {"id":"send","component":"Button","child":"label",
                    "@checks":[{"condition":{"@call":"numeric","args":{"value":amount,"max":0.3}}}],
                    "action":{"event":{"name":"save","context":{"amount":amount}}}},
                {"id":"label","component":"Text","text":"Save"}
            ]),
            json!({"amount":0.3}),
        ))
        .unwrap();
    assert!(panel.can_activate("main", "send"));
    for steps in [4, 6, 12] {
        panel
            .apply(&update(json!([{
                "id":"slider","component":"Slider","min":0.1,"max":0.5,"steps":steps,"value":amount
            }])))
            .unwrap();
        for value in [0.3, 0.31] {
            panel.edit("main", "slider", json!(value)).unwrap();
            assert!(panel.can_activate("main", "send"), "steps={steps}");
            assert_eq!(
                panel.action("main", "send").unwrap()["action"]["context"]["amount"],
                0.3
            );
        }
    }
}

#[test]
fn slider_interpolation_handles_large_integer_products_and_overflowing_spans() {
    for (edge, steps) in [(4e15, 8_000_000_000_000_000_u64), (1e308, 6)] {
        let mut panel = Panel::default();
        panel
            .apply(&create(
                json!([{
                    "id":"root","component":"Slider","min":-edge,"max":edge,"steps":steps,"value":0
                }]),
                json!({}),
            ))
            .unwrap();
        panel.edit("main", "root", json!(0.)).unwrap();
        assert_eq!(panel.tree("main").unwrap().props["value"], 0.);
    }
}

#[test]
fn integer_slider_ticks_pass_inclusive_bounds_and_send_the_exact_value() {
    let mut panel = Panel::default();
    let amount = json!({"@path":"/amount"});
    panel
        .apply(&create(
            json!([
                {"id":"root","component":"Column","children":["slider","send"]},
                {"id":"slider","component":"Slider","max":100,"steps":100,"value":amount},
                {"id":"send","component":"Button","child":"label",
                    "@checks":[{"condition":{"@call":"numeric","args":{"value":amount,"min":29}}}],
                    "action":{"event":{"name":"save","context":{"amount":amount}}}},
                {"id":"label","component":"Text","text":"Save"}
            ]),
            json!({"amount":0}),
        ))
        .unwrap();
    assert!(!panel.can_activate("main", "send"));
    panel.edit("main", "slider", json!(29)).unwrap();
    assert!(panel.can_activate("main", "send"));
    assert_eq!(
        panel.action("main", "send").unwrap()["action"]["context"]["amount"].as_f64(),
        Some(29.)
    );
}

#[test]
fn checkbox_checks_and_logical_calls_use_the_same_dynamic_boolean() {
    let flag = json!({"@path":"/flag"});
    for (value, expected) in [
        (json!("TRUE"), true),
        (json!(1), true),
        (json!(-0.25), true),
        (json!("false"), false),
        (json!(0), false),
        (json!({"valid":false}), false),
        (json!(null), false),
    ] {
        let mut panel = Panel::default();
        panel
            .apply(&create(
                json!([
                    {"id":"root","component":"Column","children":["direct","logical"]},
                    {"id":"direct","component":"CheckBox","label":"Value","value":flag,
                        "@accessibility":{"hidden":flag},
                        "@checks":[{"condition":flag,"message":"Invalid"}]},
                    {"id":"logical","component":"CheckBox","label":"Computed",
                        "value":{"@call":"and","args":{"values":[true,flag]}}}
                ]),
                json!({"flag":value}),
            ))
            .unwrap();
        let tree = panel.tree("main").unwrap();
        assert_eq!(tree.children[0].props["value"], expected, "{value}");
        assert_eq!(tree.children[0].props["accessibility"]["hidden"], expected);
        assert_eq!(tree.children[1].props["value"], expected, "{value}");
        assert_eq!(tree.children[0].errors.is_empty(), expected, "{value}");
    }
}

#[test]
fn dynamic_strings_format_display_text_and_messages_but_keep_context_typed() {
    let binding = json!({"@path":"/item"});
    for (value, expected) in [
        (json!(42), Some("42")),
        (json!(false), Some("false")),
        (json!(true), Some("true")),
        (json!(null), None),
        (json!({"a":[true,42]}), Some(r#"{"a":[true,42]}"#)),
        (json!(1e-6), Some("0.000001")),
        (json!(1e-7), Some("1e-7")),
        (json!(1e21), Some("1e+21")),
        (json!(-0.0), Some("0")),
    ] {
        let mut panel = Panel::default();
        panel.apply(&create(json!([
            {"id":"root","component":"Button","child":"label",
                "action":{"event":{"name":"run","userMessage":binding,"context":{"item":binding}}}},
            {"id":"label","component":"Text","text":binding,
                "@accessibility":{"label":binding}}
        ]), json!({"item":value}))).unwrap();
        let props = &panel.tree("main").unwrap().children[0].props;
        assert_eq!(props["text"], json!(expected), "{value}");
        assert_eq!(props["accessibility"]["label"], json!(expected));
        assert_eq!(
            component_text_runs(props)
                .iter()
                .map(|run| run.text.as_str())
                .collect::<String>(),
            expected.unwrap_or_default()
        );
        let message = panel.action("main", "root").unwrap();
        assert_eq!(
            message["action"].get("userMessage"),
            expected.map(Value::from).as_ref()
        );
        assert_eq!(message["action"]["context"]["item"], value);
    }
}

#[test]
fn logical_operators_coerce_resolved_values_but_reject_missing_bindings() {
    let mut panel = Panel::default();
    let blocked = json!({"@path":"/blocked"});
    let condition = json!({"@call":"not","args":{"value":blocked}});
    panel
        .apply(&create(
            json!([
                {"id":"root","component":"Button","child":"label",
                    "@checks":[{"condition":condition}],
                    "action":{"event":{"name":"submit","context":{}}}},
                {"id":"label","component":"Text","text":"Submit"}
            ]),
            json!({}),
        ))
        .unwrap();
    assert!(!panel.can_activate("main", "root"));
    for (value, allowed) in [
        (json!("false"), true),
        (json!(0), true),
        (json!(false), true),
        (json!({"valid":false}), true),
        (json!({"valid":"true"}), true),
        (json!([]), true),
        (json!("yes"), true),
        (json!("TrUe"), false),
        (json!(-0.1), false),
        (json!(true), false),
        (json!({"valid":true}), false),
    ] {
        panel
            .apply(&json!({"version":"1.0","updateDataModel":{
                "surfaceId":"main","path":"/blocked","value":value
            }}))
            .unwrap();
        assert_eq!(panel.can_activate("main", "root"), allowed, "{value}");
    }
    panel
        .apply(&update(json!([{
            "id":"root","component":"Button","child":"label",
            "action":{"event":{"name":"submit","context":{
                "all":{"@call":"and","args":{"values":[true,blocked]}},
                "any":{"@call":"or","args":{"values":[false,blocked]}}
            }}}
        }])))
        .unwrap();
    for (value, truth) in [(json!("true"), true), (json!(0), false)] {
        panel
            .apply(&json!({"version":"1.0","updateDataModel":{
                "surfaceId":"main","path":"/blocked","value":value
            }}))
            .unwrap();
        assert_eq!(
            panel.action("main", "root").unwrap()["action"]["context"],
            json!({"all":truth,"any":truth})
        );
    }
}

#[test]
fn dynamic_open_url_and_svg_paths_resolve_without_relaxing_url_checks() {
    let mut panel = Panel::default();
    let button = |url: Value| {
        json!({
            "id":"root","component":"Button","child":"icon",
            "action":{"functionCall":{"@call":"openUrl","args":{"url":url}}}
        })
    };
    let icon = |path: Value| json!({"id":"icon","component":"Icon","name":{"svgPath":path}});
    let components = json!([
        button(json!({"@path":"/url"})),
        icon(json!({"@path":"/svg"}))
    ]);
    panel
        .apply(&create(
            components,
            json!({"url":"https://example.org/", "svg":"M1 2"}),
        ))
        .unwrap();
    assert!(panel.can_activate("main", "root"));
    assert_eq!(
        panel.tree("main").unwrap().children[0].props["name"]["svgPath"],
        "M1 2"
    );
    panel
        .apply(&json!({"version":"1.0","updateDataModel":{
            "surfaceId":"main","path":"/url","value":"file:///private"
        }}))
        .unwrap();
    assert!(!panel.can_activate("main", "root"));

    let format = |value: &str| json!({"@call":"formatString","args":{"value":value}});
    panel
        .apply(&update(json!([
            button(format("https://example.org/page")),
            icon(format("M3 4"))
        ])))
        .unwrap();
    assert!(panel.can_activate("main", "root"));
    assert_eq!(
        panel.tree("main").unwrap().children[0].props["name"]["svgPath"],
        "M3 4"
    );
    for invalid in [
        button(json!("bad uri")),
        button(json!({"@path":123})),
        icon(json!(42)),
        icon(json!({"@call":"formatString","args":{}})),
    ] {
        assert!(panel.apply(&update(json!([invalid]))).is_err());
    }
}

#[test]
fn only_current_catalog_calls_are_normalized_and_literal_catalog_ids_survive() {
    let mut panel = Panel::default();
    let button = |catalog: &str| {
        json!({
            "id":"root","component":"Button","child":"label",
            "@checks":[{"condition":{"@call":"required","catalogId":catalog,"args":{"value":"abc"}}}],
            "action":{"event":{"name":"send","context":{
                "input":{"catalogId":"literal","caption":{"@call":"formatString","catalogId":BASIC_CATALOG,"args":{"value":"42"}}}
            }}}
        })
    };
    panel
        .apply(&create(
            json!([
                button(BASIC_CATALOG),
                {"id":"label","component":"Text","text":"Send"}
            ]),
            json!({}),
        ))
        .unwrap();
    assert!(
        panel
            .apply(&update(json!([button("https://example.org/other")])))
            .is_err()
    );
    let action = panel.action("main", "root").unwrap();
    assert_eq!(
        action["action"]["context"]["input"],
        json!({"catalogId":"literal","caption":"42"})
    );
}

#[test]
fn user_message_is_resolved_in_the_clicked_row() {
    let mut panel = Panel::default();
    let button = |value: Value| {
        json!({
            "id":"send","component":"Button","child":"label",
            "action":{"event":{"name":"send","userMessage":value,"context":{"row":{"@call":"@index","args":{"offset":1}}}}}
        })
    };
    panel
        .apply(&create(
            json!([
                {"id":"root","component":"List","children":{"componentId":"row","path":"/items"}},
                {"id":"row","component":"Card","child":"send"},
                button(json!({"@path":"name"})),
                {"id":"label","component":"Text","text":"Send"}
            ]),
            json!({"items":[{"name":"A"},{"name":"B"}]}),
        ))
        .unwrap();
    let key = panel.tree("main").unwrap().children[1].children[0]
        .key
        .clone();
    let action = panel.activate_instance("main", &key).unwrap().unwrap();
    assert_eq!(action["action"]["userMessage"], "B");
    assert_eq!(action["action"]["context"]["row"], 2);
    panel
        .apply(&update(json!([button(json!("Send"))])))
        .unwrap();
    assert!(panel.activate_instance("main", &key).is_err());
    let key = panel.tree("main").unwrap().children[1].children[0]
        .key
        .clone();
    assert_eq!(
        panel.activate_instance("main", &key).unwrap().unwrap()["action"]["userMessage"],
        "Send"
    );
}

#[test]
fn video_poster_and_plain_output_survive_the_same_batch() {
    let mut panel = Panel::default();
    let log = "![log](report.png) **failed**";
    panel.apply(&create(json!([
        {"id":"root","component":"Column","children":["clip","output"]},
        {"id":"clip","component":"Video","url":"https://example.org/a.mp4","posterUrl":{"@path":"/image"}},
        {"id":"output","component":"Text","text":log,"@metadata":{"extensions":{"omochiMarkdown":false}}}
    ]), json!({"image":"https://example.org/a.jpg"}))).unwrap();
    let tree = panel.tree("main").unwrap();
    assert_eq!(tree.children[0].props["url"], "https://example.org/a.mp4");
    assert_eq!(
        tree.children[0].props["posterUrl"],
        "https://example.org/a.jpg"
    );
    let runs = component_text_runs(&tree.children[1].props);
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].text, log);
    assert_eq!(runs[0].style, TextStyle::default());
    panel.set_network_media(false).unwrap();
    assert!(panel.tree("main").unwrap().children[0].props["posterUrl"].is_null());
}

#[test]
fn parent_and_child_errors_keep_the_requested_path() {
    let panel = Panel::default();
    for code in ["VALIDATION_FAILED", "UNALLOWED_CHILD", "UNALLOWED_PARENT"] {
        assert_eq!(
            panel.client_error("main", code, "/child", "Invalid")["error"]["path"],
            "/child"
        );
        assert_eq!(
            omochi_renderer_core::PanelHandle::error("main", code, "Invalid")["error"]["path"],
            ""
        );
    }
}

#[test]
fn formatting_actions_match_web_for_resolved_values_only() {
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../../spec/fixtures/native-renderer-1.0.json"
    ))
    .unwrap();
    for case in fixture["formatActions"].as_array().unwrap() {
        let mut panel = Panel::default();
        panel.set_locale("en-US").unwrap();
        panel.apply(&create(json!([
            {"id":"root","component":"Button","child":"label","action":{"event":case["event"]}},
            {"id":"label","component":"Text","text":"Save"}
        ]),json!({}))).unwrap();
        assert!(panel.action("main", "root").is_none());
        for example in case["examples"].as_array().unwrap() {
            panel
                .apply(&json!({"version":"1.0","updateDataModel":{
                    "surfaceId":"main","path":"/","value":{"value":example["value"]}
                }}))
                .unwrap();
            if example["blocked"] == true {
                assert!(panel.action("main", "root").is_none());
                continue;
            }
            let message = panel
                .action("main", "root")
                .unwrap_or_else(|| panic!("{case} {example}"));
            let action = &message["action"];
            assert_eq!(action["context"], example["context"], "{example}");
            assert_eq!(
                action.get("userMessage"),
                example.get("userMessage"),
                "{example}"
            );
        }
    }
}

#[test]
fn pluralize_uses_the_locale_when_the_explicit_count_is_omitted() {
    let mut panel = Panel::default();
    panel.set_locale("fr-FR").unwrap();
    panel.apply(&create(json!([
        {"id":"root","component":"Button","child":"label","action":{"event":{"name":"save","context":{
            "explicit":{"@call":"pluralize","args":{"value":0,"zero":"Empty","one":"Single","other":"Full"}},
            "fallback":{"@call":"pluralize","args":{"value":0,"one":"Single","other":"Full"}}
        }}}},
        {"id":"label","component":"Text","text":"Save"}
    ]),json!({}))).unwrap();
    assert_eq!(
        panel.action("main", "root").unwrap()["action"]["context"],
        json!({"explicit":"Empty","fallback":"Single"})
    );
}
