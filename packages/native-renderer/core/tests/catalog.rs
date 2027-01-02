use omochi_renderer_core::{BASIC_CATALOG, Node, Panel};
use serde_json::{Value, json};
use std::collections::HashSet;

fn fixture() -> Panel {
    let mut p = Panel::default();
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../../spec/fixtures/native-renderer-1.0.json"
    ))
    .unwrap();
    for msg in fixture["initial"].as_array().unwrap() {
        p.apply(msg).unwrap();
    }
    p
}
fn nodes(root: &Node) -> Vec<&Node> {
    let mut result = vec![root];
    for child in &root.children {
        result.extend(nodes(child));
    }
    result
}
#[test]
fn catalog_instances_edit_validate_and_dispatch_in_their_own_scope() {
    let mut panel = fixture();
    let handle = panel.handle();
    let root = panel.tree("main").unwrap();
    let all = nodes(&root);
    assert_eq!(
        all.iter()
            .map(|n| n.kind.as_str())
            .collect::<HashSet<_>>()
            .len(),
        18
    );
    let key = |id: &str| {
        all.iter()
            .filter(|n| n.id == id)
            .nth(1)
            .unwrap()
            .key
            .as_str()
    };
    assert!(handle.activate("main", "save").is_err());
    for (kind, value) in [
        ("name", json!("Mio")),
        ("choices", json!(["phone"])),
        ("opt", json!(true)),
        ("slider", json!(0.75)),
        ("date", json!("2026-02-28")),
    ] {
        handle.edit("main", key(kind), value).unwrap();
    }
    for (kind, invalid) in [
        ("choices", json!(["unknown"])),
        ("slider", json!(2)),
        ("date", json!("2026-02-30")),
    ] {
        assert!(handle.edit("main", key(kind), invalid).is_err());
    }
    let action = panel.activate("main", key("save")).unwrap().unwrap();
    assert!(action.get("metadata").is_none());
    assert_eq!(
        action["action"]["context"]["contact"],
        json!({"name":"Mio","channels":["phone"],"subscribed":true,"volume":0.75,"date":"2026-02-28"})
    );
    assert_eq!(action["version"], "1.0");
    assert_eq!(action["action"]["sourceComponentId"], "save");
    handle.edit("main", key("name"), json!("")).unwrap();
    assert!(handle.activate("main", key("save")).is_err());
    let updated = panel.tree("main").unwrap();
    let updated = nodes(&updated);
    assert_eq!(
        updated
            .iter()
            .find(|n| n.key == key("name"))
            .unwrap()
            .errors,
        ["Enter a name"]
    );
    assert!(
        updated
            .iter()
            .find(|n| n.key == key("name"))
            .unwrap()
            .enabled
    );
    assert_eq!(
        updated
            .iter()
            .find(|n| n.key == key("label"))
            .unwrap()
            .props["text"],
        "Name: "
    );
    panel
        .apply(&json!({"version":"1.0","deleteSurface":{"surfaceId":"main"}}))
        .unwrap();
    panel.apply(&json!({"version":"1.0","createSurface":{"surfaceId":"main","catalogId":BASIC_CATALOG}})).unwrap();
    assert!(handle.edit("main", key("name"), json!("stale")).is_err());
    assert_eq!(
        Panel::capabilities()["1.0"]["supportedCatalogIds"][0],
        BASIC_CATALOG
    );
}
#[test]
fn evaluates_catalog_functions_with_locale_and_nested_interpolation() {
    let mut panel = fixture();
    panel.set_locale("en-US").unwrap();
    let expr = |name: &str, args: Value| json!({"@call":name,"args":args});
    panel.apply(&json!({"version":"1.0","updateDataModel":{"surfaceId":"main","path":"/flag","value":true}})).unwrap();
    let flag = json!({"@path":"/flag"});
    let context = json!({
        "raw":flag,
        "flag":expr("formatString", json!({"value":flag})),
        "matches":expr("regex", json!({"value":flag,"pattern":"^true$"})),
        "required":expr("required",json!({"value":false})),
        "regex":expr("regex",json!({"value":"aa","pattern":"^(a){2}$"})),
        "email":expr("email",json!({"value":"sue@example.com"})),
        "length":expr("length",json!({"value":"あい","min":2,"max":2})),
        "numeric":expr("numeric",json!({"value":1.5,"max":2})),
        "and":expr("and",json!({"values":[true,true]})),
        "or":expr("or",json!({"values":[false,true]})),
        "not":expr("not",json!({"value":false})),
        "number":expr("formatNumber",json!({"value":12345.675,"decimals":2,"grouping":false})),
        "money":expr("formatCurrency",json!({"value":12345,"currency":"USD","decimals":3})),
        "day":expr("formatDate",json!({"value":"2026-01-16","format":"EEEE, dd MMM yyyy"})),
        "plural":expr("pluralize",json!({"value":2,"one":"item","other":"items"})),
        "string":expr("formatString",json!({"value":r"\${literal} ${formatNumber(value:${/users/0/volume}, decimals:2)} ${/users/1/name}"})),
    });
    let definitions = json!({"version":"1.0","updateComponents":{"surfaceId":"main","components":[
        {"id":"root","component":"Button","child":"saveLabel","action":{"event":{"name":"test","context":context}}}]}});
    panel.apply(&definitions).unwrap();
    // Backreferences are outside the common SDK subset, even in action inputs.
    let mut invalid = definitions;
    invalid["updateComponents"]["components"][0]["action"]["event"]["context"]["regex"]["args"]["pattern"] =
        json!(r"^(a)\1$");
    assert!(panel.apply(&invalid).is_err());
    let action = panel.activate("main", "root").unwrap().unwrap();
    let c = &action["action"]["context"];
    for key in ["required", "regex", "email", "length", "numeric"] {
        assert_eq!(c[key], json!({"valid":true}), "{key}");
    }
    for key in ["and", "or", "not"] {
        assert_eq!(c[key], true, "{key}");
    }
    assert_eq!(c["raw"], true);
    assert_eq!(c["flag"], "true");
    assert_eq!(c["matches"], json!({"valid":true}));
    assert_eq!(c["number"], "12345.68");
    assert_eq!(c["money"], "$12,345.000");
    assert_eq!(c["day"], "Friday, 16 Jan 2026");
    assert_eq!(c["plural"], "items");
    assert_eq!(c["string"], "${literal} 0.50 Ren");
    panel.set_locale("fr-FR").unwrap();
    let c = panel.action("main", "root").unwrap();
    assert_eq!(c["action"]["context"]["day"], "vendredi, 16 janv. 2026");
}
#[test]
fn urls_require_explicit_interaction_and_a_host_for_relative_paths() {
    let mut p = fixture();
    p.set_base_url("https://example.org/app/").unwrap();
    for (url, expected) in [
        ("assets/a.png", Some("https://example.org/app/assets/a.png")),
        ("javascript:alert(1)", None),
        ("/\t/other.example", None),
        ("https:bad", None),
        ("https:///bad", None),
        (" file:///etc/hosts ", None),
    ] {
        p.apply(&json!({"version":"1.0","updateComponents":{"surfaceId":"main","components":[{"id":"root","component":"Image","url":url}]}})).unwrap();
        assert_eq!(p.tree("main").unwrap().props["url"].as_str(), expected);
    }
    let button = |url: Value| json!({"version":"1.0","updateComponents":{"surfaceId":"main","components":[{"id":"root","component":"Button","child":"saveLabel","action":{"functionCall":{"@call":"openUrl","args":{"url":url}}}}]}});
    assert!(p.apply(&button(json!("docs/index.html"))).is_err());
    p.apply(&json!({"version":"1.0","updateDataModel":{
        "surfaceId":"main","path":"/url","value":"docs/index.html"
    }}))
    .unwrap();
    p.apply(&button(json!({"@path":"/url"}))).unwrap();
    assert!(p.can_activate("main", "root"));
    p.apply(&button(json!("file:///private"))).unwrap();
    assert!(!p.can_activate("main", "root"));
    assert!(p.activate("main", "root").is_err());
}

#[test]
fn validation_feedback_carries_path_and_version_without_models() {
    let mut panel = fixture();
    for mut message in [json!({}), json!({"version":2}), json!({"version":"9.9"})] {
        message["deleteSurface"] = json!({"surfaceId":"main"});
        let error = panel.apply_with_feedback(&message).unwrap_err();
        assert_eq!(error["error"]["code"], "VALIDATION_FAILED");
        assert_eq!(error["error"]["path"], "/version");
    }
    let message = json!({"version":"1.0","updateComponents":{"surfaceId":"main","components":[
        {"id":"root","component":"Row","children":[]},{"id":"bad","component":"Unknown"}
    ]}});
    let error = panel.apply_with_feedback(&message).unwrap_err();
    assert_eq!(error["version"], "1.0");
    assert_eq!(error["error"]["code"], "VALIDATION_FAILED");
    assert_eq!(error["error"]["path"], "/components/1/component");
    assert!(error.get("metadata").is_none());
    assert_eq!(panel.tree("main").unwrap().kind, "Column");
}

#[test]
fn rejects_incomplete_calls_in_nested_arrays_without_replacing_the_panel() {
    let mut panel = fixture();
    for values in [
        json!([[{"@call":"formatDate"}]]),
        json!([[{"@call":"omochiMergeObjects","args":{"objects":[{"a":1}],"entries":[["b",2]]}}]]),
        json!([[{"@call":"omochiMergeObjects","args":{}}]]),
        json!([[{"@call":"omochiMergeObjects","args":{"objects":42}}]]),
        json!([[{"@call":"omochiMergeObjects","args":{"objects":[null]}}]]),
        json!([[{"@call":"omochiMergeObjects","args":{"entries":[1]}}]]),
        json!([[{"@call":"omochiObjectFromEntries","args":{"entries":[["key"]]}}]]),
        json!([[{"@call":"omochiObjectFromEntries","args":{"entries":[[2,true]]}}]]),
        json!([[{"@call":"omochiMergeObjects","args":{"entries":[],"extra":true}}]]),
        json!({"@call":"omochiObjectFromEntries","args":{"entries":{"@call":"formatDate","args":{}}}}),
    ] {
        let update = json!({"version":"1.0","updateComponents":{"surfaceId":"main","components":[
            {"id":"root","component":"Button","child":"saveLabel","action":{"event":{
                "name":"invalid","context":{"values":values}
            }}}
        ]}});
        let error = panel.apply_with_feedback(&update).unwrap_err();
        assert_eq!(error["error"]["code"], "VALIDATION_FAILED");
        assert_eq!(panel.tree("main").unwrap().kind, "Column");
    }
    assert!(panel.apply(&json!({"version":"1.0","updateDataModel":{"surfaceId":"main","path":"/users/0/name","value":"Updated"}})).is_ok());
}

#[test]
fn producer_ids_and_generated_keys_select_their_own_buttons() {
    let mut panel = fixture();
    let mut children = vec!["save", "save0", "save1"];
    let mut defs: Vec<_> = children.iter().map(|id|
        json!({"id":id,"component":"Button","child":"saveLabel","action":{"event":{"name":id}}})
    ).collect();
    children.push("save");
    defs.push(json!({"id":"root","component":"Row","children":children}));
    panel
        .apply(&json!({"version":"1.0","updateComponents":{"surfaceId":"main","components":defs}}))
        .unwrap();
    let root = panel.tree("main").unwrap();
    for child in &root.children {
        assert_eq!(
            panel.action("main", &child.key).unwrap()["action"]["name"],
            child.id
        );
        if child.id != "save" {
            assert_eq!(
                panel.action("main", &child.id).unwrap()["action"]["name"],
                child.id
            );
        }
    }
    assert!(panel.action("main", "save").is_none());
}

#[test]
fn formatted_dates_preserve_wall_time_on_both_sides_of_midnight() {
    let mut panel = fixture();
    panel.set_locale("en-US").unwrap();
    for stamp in [
        "2026-01-16T00:30:00+09:00",
        "2026-01-16T23:30:00-09:00",
        "2026-01-16T12:30",
        "2026-01-16T00:30+09:00",
        "2026-01-16T23:30-09:00",
        "2026-01-16T00:30Z",
    ] {
        panel.apply(&json!({"version":"1.0","updateComponents":{"surfaceId":"main","components":[
            {"id":"root","component":"Text","text":{"@call":"formatDate","args":{"value":stamp,"format":"yyyy-MM-dd HH:mm"}}}
        ]}})).unwrap();
        assert_eq!(
            panel.tree("main").unwrap().props["text"],
            format!("2026-01-16 {}", &stamp[11..16])
        );
    }
}

#[test]
fn inline_styles_preserve_nested_unicode_and_inert_content() {
    let runs = omochi_renderer_core::text_runs(
        "**日 *月*** and `code` ~~old~~\n\n![夕](https://example.test/image)",
    );
    assert_eq!(
        runs.iter().map(|r| r.text.as_str()).collect::<String>(),
        "日 月 and code old\n夕"
    );
    assert!(runs[0].style.bold && !runs[0].style.italic);
    assert!(runs[1].style.bold && runs[1].style.italic);
    assert!(runs.iter().any(|r| r.text == "code" && r.style.code));
    assert!(runs.iter().any(|r| r.text == "old" && r.style.strike));
}

#[test]
fn a_later_id_collision_preserves_local_edits() {
    let mut panel = fixture();
    let update = |defs: Value| json!({"version":"1.0","updateComponents":{"surfaceId":"main","components":defs}});
    panel
        .apply(&update(json!([
            {"component":"Row","id":"root","children":["name"]},
            {"component":"TextField","id":"name","label":"Name","value":"initial"}
        ])))
        .unwrap();
    let root = panel.tree("main").unwrap();
    panel
        .edit("main", &root.children[0].key, json!("edited"))
        .unwrap();
    panel
        .apply(&update(json!([
            {"component":"Text","id":root.key,"text":"unused"},
            {"component":"Text","id":root.children[0].key,"text":"unused"}
        ])))
        .unwrap_err();
    let next = panel.tree("main").unwrap();
    assert_eq!(next.children[0].props["value"], "edited");
    assert_eq!(root.children[0].key, next.children[0].key);
    panel
        .edit("main", &next.children[0].key, json!("current"))
        .unwrap();
    assert_eq!(
        panel.tree("main").unwrap().children[0].props["value"],
        "current"
    );
}

#[test]
fn mounted_callbacks_never_resolve_stale_keys_as_new_producer_ids() {
    let mut panel = fixture();
    let update = |defs: Value| json!({"version":"1.0","updateComponents":{"surfaceId":"main","components":defs}});
    let row = |children: Value| json!({"component":"Row","id":"root","children":children});
    let button = |id: &str| json!({"id":id,"component":"Button","child":"saveLabel","action":{"event":{"name":id}}});
    let field =
        |id: &str| json!({"id":id,"component":"TextField","label":"Name","value":"initial"});
    panel
        .apply(&update(json!([
            row(json!(["save", "name"])),
            button("save"),
            field("name")
        ])))
        .unwrap();
    let original = panel.tree("main").unwrap();
    let old_button = &original.children[0].key;
    let old_field = &original.children[1].key;
    panel
        .apply(&update(json!([
            row(json!(["save", "name", old_button, old_field])),
            button(old_button),
            field(old_field)
        ])))
        .unwrap_err();
    panel
        .apply(&update(json!([
            row(json!(["other", "fresh"])),
            button("other"),
            field("fresh")
        ])))
        .unwrap();
    assert!(panel.activate_instance("main", old_button).is_err());
    assert!(
        panel
            .edit_instance("main", old_field, json!("stale"))
            .is_err()
    );
    let current = panel.tree("main").unwrap();
    assert_eq!(current.children[1].props["value"], "initial");
    assert!(panel.action("main", old_button).is_none());
    assert_eq!(
        panel
            .activate_instance("main", &current.children[0].key)
            .unwrap()
            .unwrap()["action"]["name"],
        "other"
    );
    panel
        .edit_instance("main", &current.children[1].key, json!("current"))
        .unwrap();
    assert_eq!(
        panel.tree("main").unwrap().children[1].props["value"],
        "current"
    );
}

#[test]
fn markdown_table_preserves_rows_columns_and_inline_styles() {
    let runs = omochi_renderer_core::text_runs("| Debit | Credit |\n|---|---|\n| 1 | **200** |");
    assert_eq!(
        runs.iter().map(|r| r.text.as_str()).collect::<String>(),
        "Debit | Credit\n1 | 200"
    );
    assert!(runs.last().unwrap().style.bold);
}

#[test]
fn markdown_task_lists_keep_completed_and_pending_items_distinct() {
    let runs = omochi_renderer_core::text_runs("- [x] Done\n- [ ] Pending\n- Ordinary");
    assert_eq!(
        runs.iter().map(|r| r.text.as_str()).collect::<String>(),
        "• [x] Done\n• [ ] Pending\n• Ordinary"
    );
}

#[test]
fn footnotes_keep_matching_markers_and_styled_definitions() {
    let runs =
        omochi_renderer_core::text_runs("A[^One], B[^two].\n\n[^two]: *second*\n\n[^one]: first");
    assert_eq!(
        runs.iter().map(|r| r.text.as_str()).collect::<String>(),
        "A[^one], B[^two].\n[^two]: second\n[^one]: first"
    );
    assert!(
        runs.iter()
            .any(|run| run.text == "second" && run.style.italic)
    );
}

#[test]
fn markdown_separates_visible_blocks_and_keeps_horizontal_rules() {
    let runs =
        omochi_renderer_core::text_runs("[url]: https://example.org\n\n[Open][url]\n\n---\n\nNext");
    assert_eq!(
        runs.iter().map(|r| r.text.as_str()).collect::<String>(),
        "Open\n───\nNext"
    );
}

#[test]
fn date_input_enforces_literal_and_bound_limits_on_zoned_minute_edits() {
    let mut panel = fixture();
    panel.apply(&json!({"version":"1.0","updateDataModel":{"surfaceId":"main","path":"/latest","value":"2026-05-01T10:30Z"}})).unwrap();
    for max in [json!("2026-05-01T10:30:00Z"), json!({"@path":"/latest"})] {
        panel.apply(&json!({"version":"1.0","updateComponents":{"surfaceId":"main","components":[
            {"component":"DateTimeInput","id":"root","value":"2026-05-01T12:29+02:00","enableDate":true,"enableTime":true,"max":max}
        ]}})).unwrap();
        panel
            .edit("main", "root", json!("2026-05-01T12:30+02:00"))
            .unwrap();
        assert!(
            panel
                .edit("main", "root", json!("2026-05-01T12:31+02:00"))
                .is_err()
        );
    }
}

#[test]
fn markdown_indents_nested_list_items_and_restores_parent_depth() {
    let runs = omochi_renderer_core::text_runs("- Project\n  1. Task\n     - Step\n- Other");
    assert_eq!(
        runs.iter().map(|r| r.text.as_str()).collect::<String>(),
        "• Project\n  1. Task\n    • Step\n• Other"
    );
}

#[test]
fn markdown_marks_each_quoted_line_and_keeps_nested_styles() {
    let runs =
        omochi_renderer_core::text_runs("> *first* line\n> continued\n>\n> > nested\n\noutside");
    assert_eq!(
        runs.iter().map(|r| r.text.as_str()).collect::<String>(),
        "> first line\n> continued\n> > nested\noutside"
    );
    assert!(
        runs.iter()
            .any(|run| run.text == "first" && run.style.italic)
    );
}

#[test]
fn embedded_media_policy_filters_theme_and_bound_resources() {
    let mut p = Panel::default();
    p.set_network_media(false).unwrap();
    p.set_base_url("https://example.org/app/").unwrap();
    p.apply(&json!({"version":"1.0","createSurface":{"surfaceId":"main","catalogId":omochi_renderer_core::BASIC_CATALOG,"metadata":{"extensions":{"omochiTheme":{"iconUrl":"https://example.org/icon.png"}}}}})).unwrap();
    assert!(p.theme("main")["iconUrl"].is_null());
    for kind in ["Image", "Video", "AudioPlayer"] {
        p.apply(&json!({"version":"1.0","updateComponents":{"surfaceId":"main","components":[{"id":"root","component":kind,"url":{"@path":"/resource"}}]}})).unwrap();
        for (url, expected) in [
            ("assets/picture", None),
            ("https://example.org/media", None),
            (
                "data:image/png;base64,AA==",
                Some("data:image/png;base64,AA=="),
            ),
        ] {
            p.apply(&json!({"version":"1.0","updateDataModel":{"surfaceId":"main","path":"/resource","value":url}})).unwrap();
            assert_eq!(p.tree("main").unwrap().props["url"].as_str(), expected);
        }
    }
}

#[test]
fn component_replacements_require_a_unique_id_and_type() {
    let mut p = fixture();
    let update = |entries: Value| json!({"version":"1.0","updateComponents":{"surfaceId":"main","components":entries}});
    p.apply(&update(
        json!([{"id":"root","component":"Text","text":"old","@metadata":{"extensions":{"omochiHeading":"h1"}}}]),
    ))
    .unwrap();
    assert!(p.apply(&update(json!([{"id":"root","component":"Column","children":[]},{"id":"root","component":"Text","text":"new"}]))).is_err());
    assert!(
        p.apply(&update(json!([{"id":"root","text":"discarded"}])))
            .is_err()
    );
    assert_eq!(p.tree("main").unwrap().props["text"], "old");
    p.apply(&update(
        json!([{"id":"root","component":"Text","text":"new"}]),
    ))
    .unwrap();
    assert_eq!(p.tree("main").unwrap().props["text"], "new");
    assert!(p.tree("main").unwrap().props["variant"].is_null());
}
