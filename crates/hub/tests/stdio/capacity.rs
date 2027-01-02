use super::*;
use crate::capacity::CapacityError;

async fn replay(messages: &[Value]) -> (Result<()>, Vec<Value>) {
    let mut stream = Vec::new();
    for message in messages {
        serde_json::to_writer(&mut stream, message).unwrap();
        stream.push(b'\n');
    }
    let (backend, task) = Backend::attach(
        std::io::Cursor::new(stream),
        tokio::io::sink(),
        CancellationToken::new(),
    );
    (task.await.unwrap(), backend.subscribe().await.snapshot)
}

#[tokio::test]
async fn absent_delete_validates_the_input_without_charging_a_delivery_scope() {
    let create = json!({"version":"1.0","createSurface":{"surfaceId":"main","catalogId":"test"}});
    let delete = |id: &str| json!({"version":"1.0","deleteSurface":{"surfaceId":id}});
    let update =
        json!({"version":"1.0","updateDataModel":{"surfaceId":"main","path":"/","value":{"x":42}}});
    let (result, messages) = replay(&[
        create.clone(),
        delete(&"x".repeat(MAX_FRAME_BYTES / 2)),
        update.clone(),
    ])
    .await;
    result.unwrap();
    assert_eq!(messages, [create, update]);

    let mut malformed = delete("missing");
    malformed["deleteSurface"]["extra"] = true.into();
    for invalid in [malformed, delete(""), delete(&"x".repeat(MAX_FRAME_BYTES))] {
        assert!(replay(&[invalid]).await.0.is_err());
    }
}

#[tokio::test]
async fn slash_in_stdio_id_does_not_increase_the_route_charge() {
    let surface = format!("{}/main", "a".repeat(1024));
    let (result, messages) = replay(&[
        json!({"version":"1.0","createSurface":{"surfaceId":surface,"catalogId":"test"}}),
        json!({"version":"1.0","updateDataModel":{"surfaceId":surface,"path":"/","value":{"text":"x".repeat(4_191_650)}}}),
    ]).await;
    result.unwrap();
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[1]["updateDataModel"]["surfaceId"], surface);
}

#[tokio::test]
async fn oversized_live_create_does_not_replace_the_last_stdio_snapshot() {
    let prior = json!({"version":"1.0","createSurface":{"surfaceId":"prior","catalogId":"test"}});
    let inline = |len| {
        json!({"version":"1.0","createSurface":{
            "surfaceId":"main","catalogId":"test",
            "components":[{"id":"root","component":"Text","text":"x".repeat(2_097_152)}],
            "dataModel":{"text":"y".repeat(len)}
        }})
    };
    let (result, messages) = replay(&[prior.clone(), inline(2_096_793)]).await;
    assert_eq!(
        result.unwrap_err().downcast_ref::<CapacityError>(),
        Some(&CapacityError::MessageLimit)
    );
    assert_eq!(messages, [prior]);
    let (result, messages) = replay(&[inline(2_096_000)]).await;
    result.unwrap();
    assert_eq!(messages.len(), 3);
}
