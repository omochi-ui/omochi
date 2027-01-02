use std::path::PathBuf;

use omochi_ui::A2uiSnapshot;
use serde_json::{Value, json};

fn fixture() -> Value {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../spec/fixtures/snapshot.json");
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

#[test]
fn materializes_the_shared_snapshot_fixture() {
    let fixture = fixture();
    let mut snapshot = A2uiSnapshot::new();
    for message in fixture["messages"].as_array().unwrap() {
        snapshot.apply(message).unwrap();
    }
    assert_eq!(
        Value::Array(snapshot.messages()),
        fixture["snapshot"].clone()
    );
    let mut cursor = omochi_ui::SnapshotCursor::default();
    let mut streamed = Vec::new();
    while let Some(message) = snapshot.next_message(&mut cursor) {
        streamed.push(message);
    }
    assert_eq!(Value::Array(streamed), fixture["snapshot"].clone());
    assert!(snapshot.next_message(&mut cursor).is_none());
}

#[test]
fn materializes_gap_boundary_leaf() {
    let fixture = fixture();
    let mut snapshot = A2uiSnapshot::new();
    snapshot.apply(&fixture["messages"][0]).unwrap();
    snapshot.apply(&fixture["acceptedGapBoundary"]).unwrap();
    assert_eq!(
        snapshot.messages().last().unwrap()["updateDataModel"]["value"]["items"][10_000][10_000],
        true
    );
}

#[test]
fn rejects_duplicate_and_unknown_surfaces() {
    let mut snapshot = A2uiSnapshot::new();
    let create =
        json!({ "version": "1.0", "createSurface": { "surfaceId": "main", "catalogId": "test" } });
    snapshot.apply(&create).unwrap();
    assert!(snapshot.apply(&create).is_err());
    assert!(
        snapshot
            .apply(&json!({ "version": "1.0", "updateComponents": { "surfaceId": "other", "components": [] } }))
            .is_err()
    );
    assert_eq!(snapshot.surface_ids(), vec!["main".to_string()]);
}

#[test]
fn rejects_root_deletion_without_changing_replay() {
    let mut snapshot = A2uiSnapshot::new();
    snapshot
        .apply(&json!({ "version": "1.0", "createSurface": { "surfaceId": "main", "catalogId": "test" } }))
        .unwrap();
    snapshot
        .apply(&json!({ "version": "1.0", "updateDataModel": { "surfaceId": "main", "path": "/", "value": { "a": 1 } } }))
        .unwrap();
    snapshot
        .apply(
            &json!({ "version": "1.0", "updateDataModel": { "surfaceId": "main", "path": "/" } }),
        )
        .unwrap_err();
    assert_eq!(
        snapshot.messages().last().unwrap().clone(),
        json!({ "version": "1.0", "updateDataModel": { "surfaceId": "main", "path": "/", "value":{"a":1} } })
    );
}

#[test]
fn rejected_updates_preserve_replay() {
    let fixture = fixture();
    let fixture = &fixture["rejectedUpdates"];
    for rejected in fixture["cases"].as_array().unwrap() {
        let mut snapshot = A2uiSnapshot::new();
        for message in fixture["messages"].as_array().unwrap() {
            snapshot.apply(message).unwrap();
        }
        let before = snapshot.messages();
        assert!(
            snapshot.apply(&rejected["message"]).is_err(),
            "{}",
            rejected["name"]
        );
        assert_eq!(snapshot.messages(), before, "{}", rejected["name"]);
        let mut replay = A2uiSnapshot::new();
        let mut cursor = omochi_ui::SnapshotCursor::default();
        while let Some(message) = snapshot.next_message(&mut cursor) {
            replay.apply(&message).unwrap();
        }
        assert_eq!(replay.messages(), before);
        for message in fixture["recoveryMessages"].as_array().unwrap() {
            snapshot.apply(message).unwrap();
        }
        assert_eq!(Value::Array(snapshot.messages()), fixture["snapshot"]);
    }
}

#[test]
fn validated_replacements_check_every_entry_and_keep_first_id_order() {
    let mut snapshot = A2uiSnapshot::new();
    snapshot.apply(&fixture()["messages"][0]).unwrap();
    let batch = [
        json!({"id":"a","component":"First"}),
        json!({"id":"b","component":"Second"}),
        json!({"id":"a","value":1}),
        json!({"id":"a","value":2}),
    ];
    assert!(
        snapshot
            .with_validated_components("main", &batch, |_, _| Ok(()))
            .is_err()
    );
    let batch = [
        batch[0].clone(),
        batch[1].clone(),
        json!({"id":"c","component":"Third","value":2}),
    ];
    let mut seen = Vec::new();
    let updated = snapshot
        .with_validated_components("main", &batch, |index, wire| {
            seen.push((index, wire["component"].clone()));
            Ok(())
        })
        .unwrap();
    assert_eq!(
        seen,
        [
            (0, json!("First")),
            (1, json!("Second")),
            (2, json!("Third"))
        ]
    );
    assert_eq!(
        updated.messages()[1]["updateComponents"]["components"],
        json!([
            {"id":"a","component":"First"}, {"id":"b","component":"Second"}, {"id":"c","component":"Third","value":2}
        ])
    );
    assert!(
        snapshot
            .with_validated_components("main", &batch, |index, _| {
                if index == 2 {
                    Err("invalid superseded replacement".into())
                } else {
                    Ok(())
                }
            })
            .is_err()
    );
    assert_eq!(snapshot.messages().len(), 1);
}

#[test]
fn composing_local_writes_leaves_replay_untouched_and_limits_total_gaps() {
    use omochi_ui::data_path::overlay_model;
    let mut snapshot = A2uiSnapshot::new();
    let initial = json!({"rows":[{"note":"confirmed"}]});
    snapshot
        .apply(&json!({"version":"1.0","createSurface":{
            "surfaceId":"main","catalogId":"test","dataModel":initial
        }}))
        .unwrap();
    let replay = snapshot.messages();
    let model = snapshot.data_model("main").unwrap();
    let value = json!("draft");
    let visible = overlay_model(
        model.clone(),
        [("/rows/2/note", &value), ("/rows/0/note", &Value::Null)],
    )
    .unwrap();
    assert_eq!(visible, json!({"rows":[{},null,{"note":"draft"}]}));
    let paths: Vec<_> = (0..11).map(|i| format!("/group{i}/10000")).collect();
    assert!(overlay_model(model.clone(), paths.iter().map(|p| (p.as_str(), &value))).is_err());
    assert_eq!(model, &initial);
    assert_eq!(snapshot.messages(), replay);
}
