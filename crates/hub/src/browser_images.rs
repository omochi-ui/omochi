//! Opt-in browser image transport. Only the WS adapter can issue a fetch reference.
//! References are one-use, short-lived and bound to the exact rendering subscription.
use crate::{
    Hub,
    capacity::CapacityError,
    dashboards::ApiError,
    http::{MAX_HANDLE_BYTES, MAX_HANDLES, browser_action},
    scoped::SurfaceHandle,
};
use axum::{
    Extension,
    body::Body,
    extract::{
        Request,
        ws::{Message, WebSocket},
    },
    http::{Method, StatusCode, header},
    response::{IntoResponse, Response},
};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;

const TTL: Duration = Duration::from_secs(60);
const MAX_REFERENCES: usize = 512;
const MAX_OWNER_REFERENCES: usize = 64;
const MAX_REFERENCE_BYTES: usize = 4 * 1024 * 1024;

struct Reference {
    owner: String,
    request: u64,
    handle: SurfaceHandle,
    uri: String,
    expires: Instant,
    used: bool,
    stop: CancellationToken,
}
impl Drop for Reference {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}
#[derive(Clone)]
pub(crate) struct References {
    entries: Arc<Mutex<BTreeMap<String, Reference>>>,
    // Keep the bound until HTTP body disposal, not just until the network read ends.
    deliveries: Arc<Semaphore>,
}
impl Default for References {
    fn default() -> Self {
        Self {
            entries: Arc::default(),
            deliveries: Arc::new(Semaphore::new(2)),
        }
    }
}
impl References {
    async fn issue(
        &self,
        owner: &str,
        request: u64,
        handle: &SurfaceHandle,
        uri: &str,
    ) -> Result<String, ApiError> {
        if uri.len() > 16 * 1024 {
            return Err(ApiError::new(400, "Invalid image URI"));
        }
        handle
            .validate_current()
            .await
            .map_err(|_| ApiError::new(410, "Image scope expired"))?;
        let mut entries = self.entries.lock().unwrap();
        entries.retain(|_, r| r.expires > Instant::now() && !r.handle.is_cancelled());
        let owner_entries: Vec<_> = entries.values().filter(|r| r.owner == owner).collect();
        if owner_entries.iter().any(|r| r.request == request) {
            return Err(ApiError::new(400, "Duplicate image request"));
        }
        if owner_entries.len() >= MAX_OWNER_REFERENCES
            || entries.len() >= MAX_REFERENCES
            || entries.values().map(|r| r.uri.len()).sum::<usize>() + uri.len()
                > MAX_REFERENCE_BYTES
        {
            return Err(ApiError::new(429, "Image reference limit reached"));
        }
        let id = uuid::Uuid::new_v4().simple().to_string();
        entries.insert(
            id.clone(),
            Reference {
                owner: owner.into(),
                request,
                handle: handle.clone(),
                uri: uri.into(),
                expires: Instant::now() + TTL,
                used: false,
                stop: CancellationToken::new(),
            },
        );
        Ok(id)
    }
    fn release(&self, owner: &str, request: u64) {
        self.entries
            .lock()
            .unwrap()
            .retain(|_, r| r.owner != owner || r.request != request);
    }
    fn remove_surface(&self, owner: &str, surface: &str) {
        self.entries
            .lock()
            .unwrap()
            .retain(|_, r| r.owner != owner || r.handle.surface_id() != surface);
    }
    fn remove_owner(&self, owner: &str) {
        self.entries.lock().unwrap().retain(|_, r| r.owner != owner);
    }
}
struct Owner {
    id: String,
    references: References,
}
impl Drop for Owner {
    fn drop(&mut self) {
        self.references.remove_owner(&self.id);
    }
}

pub(crate) async fn image(
    Extension(references): Extension<References>,
    request: Request,
) -> Response {
    match fetch(references, request).await {
        Ok(response) => response,
        Err(error) => error.into_response(),
    }
}
async fn fetch(references: References, request: Request) -> Result<Response, ApiError> {
    if request.method() != Method::GET {
        return Err(ApiError::new(405, "Use GET"));
    }
    let id = request.uri().path().strip_prefix("/images/").unwrap_or("");
    if request.uri().query().is_some()
        || id.len() != 32
        || !id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(ApiError::new(404, "Image reference not found"));
    }
    let permit = references
        .deliveries
        .clone()
        .try_acquire_owned()
        .map_err(|_| ApiError::new(429, "Image delivery busy"))?;
    let (handle, uri, stop) = {
        let mut entries = references.entries.lock().unwrap();
        let r = entries
            .get_mut(id)
            .filter(|r| !r.used && r.expires > Instant::now() && !r.handle.is_cancelled())
            .ok_or_else(|| ApiError::new(410, "Image reference expired"))?;
        r.used = true;
        (r.handle.clone(), r.uri.clone(), r.stop.clone())
    };
    // Dropping the HTTP handler/body cancels any outstanding core fetch.
    let guard = stop.clone().drop_guard();
    let image = handle.image(&uri, stop.clone()).await.map_err(|error| {
        use crate::images::ImageError::*;
        let status = match error {
            Busy => 429,
            Cancelled | Unavailable => 410,
            Timeout => 504,
            Network => 502,
            _ => 422,
        };
        ApiError::new(status, &error.to_string())
    })?;
    let mime = image.mime;
    let (width, height) = (image.width, image.height);
    let length = image.bytes.len();
    let body = async_stream::stream! {
        let (_guard, _permit) = (guard, permit);
        for chunk in image.bytes.chunks(64 * 1024) {
            if stop.is_cancelled() || handle.is_cancelled() {
                yield Err(std::io::Error::other("image scope expired"));
                break;
            }
            yield Ok::<_, std::io::Error>(axum::body::Bytes::copy_from_slice(chunk));
        }
    };
    Ok(Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, mime)
        .header(header::CONTENT_LENGTH, length)
        .header("X-Omochi-Image-Width", width)
        .header("X-Omochi-Image-Height", height)
        .header(
            header::ACCESS_CONTROL_EXPOSE_HEADERS,
            "X-Omochi-Image-Width, X-Omochi-Image-Height",
        )
        .header(header::CACHE_CONTROL, "no-store")
        .header("X-Content-Type-Options", "nosniff")
        .body(Body::from_stream(body))
        .unwrap())
}

async fn send(
    writer: &mut futures_util::stream::SplitSink<WebSocket, Message>,
    value: Value,
) -> anyhow::Result<()> {
    tokio::time::timeout(
        Duration::from_secs(5),
        writer.send(Message::Text(value.to_string().into())),
    )
    .await??;
    Ok(())
}
pub(crate) async fn browser(socket: WebSocket, hub: Hub, references: References) {
    let Ok(mut subscription) = hub.subscribe_browser().await else {
        return;
    };
    let cancelled = subscription.cancellation_token();
    let owner = Owner {
        id: uuid::Uuid::new_v4().to_string(),
        references,
    };
    let (mut writer, mut reader) = socket.split();
    if send(&mut writer, json!({"omochi":"images/1","kind":"hello"}))
        .await
        .is_err()
    {
        return;
    }
    // A rejected generation remains bounded by the normal handle limits.
    // Its absent token disables both actions and image requests until delete.
    let mut handles: BTreeMap<String, (Option<String>, SurfaceHandle)> = BTreeMap::new();
    let mut delivered = 0u64;
    // A new handle becomes an action target only once the browser has
    // acknowledged applying the batch that introduced it.
    let mut pending_surface: Option<String> = None;
    let mut waiting = None;
    let mut deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    let code = loop {
        tokio::select! {
            biased;
            _ = hub.stop.cancelled() => break hub.close_code.load(std::sync::atomic::Ordering::Acquire),
            _ = cancelled.cancelled() => break 1013,
            _ = tokio::time::sleep_until(deadline), if waiting.is_some() => break 1013,
            received = reader.next() => {
                let Some(Ok(message)) = received else { break 1000 };
                let Message::Text(text) = message else {
                    if matches!(message, Message::Ping(_) | Message::Pong(_)) { continue }
                    break 1000;
                };
                let Ok(value) = serde_json::from_str::<Value>(&text) else { break 1002 };
                if value["omochi"] != "images/1" {
                    let Some(id) = value.get("action").or_else(|| value.get("error")).and_then(|v| v["surfaceId"].as_str()) else { break 1002 };
                    let handle = handles.get(id)
                        .filter(|(token, _)| token.is_some() && pending_surface.as_deref() != Some(id))
                        .map(|(_, handle)| handle);
                    if let Err(code) = browser_action(value, handle).await { break code }
                    continue;
                }
                match value["kind"].as_str() {
                    Some(kind @ ("ack" | "reject")) => {
                        let Some(sequence) = waiting.take() else { break 1002 };
                        if value["sequence"].as_u64() != Some(delivered) { break 1002 }
                        if kind == "reject" {
                            let Ok(batch) = subscription.reject(sequence) else { break 1002 };
                            let Some(handle) = &batch.handle else { break 1002 };
                            let surface = handle.surface_id();
                            let Some((token, _)) = handles.get_mut(surface) else { break 1002 };
                            *token = None;
                            owner.references.remove_surface(&owner.id, surface);
                        } else if subscription.acknowledge(sequence).is_err() { break 1002 }
                        pending_surface = None;
                    }
                    Some("release") => {
                        let Some(id) = value["id"].as_u64() else { break 1002 };
                        owner.references.release(&owner.id, id);
                    }
                    Some("image") => {
                        let (Some(id), Some(token), Some(uri)) = (value["id"].as_u64(), value["handle"].as_str(), value["uri"].as_str()) else { break 1002 };
                        let handle = handles.values().find(|(id, _)| id.as_deref() == Some(token)).map(|(_, h)| h);
                        let result = match handle {
                            Some(handle) => owner.references.issue(&owner.id, id, handle, uri).await,
                            None => Err(ApiError::new(410, "Image scope expired")),
                        };
                        let response = match result {
                            Ok(reference) => json!({"omochi":"images/1","kind":"image","id":id,"reference":reference}),
                            Err(error) => json!({"omochi":"images/1","kind":"image","id":id,"error":error.1}),
                        };
                        if send(&mut writer, response).await.is_err() { break 1001 }
                    }
                    _ => break 1002,
                }
            }
            result = subscription.next_batch(), if waiting.is_none() => {
                let batch = match result {
                    Ok(batch) => batch,
                    Err(error) if error.downcast_ref::<CapacityError>() == Some(&CapacityError::MessageLimit) => break 1009,
                    Err(_) => break 1013,
                };
                // The producer can cancel a generation while its earlier deltas
                // are queued. Retire the entry in subscription delivery order.
                if let Some(surface) = batch.message.as_deref()
                    .and_then(|v| v.pointer("/deleteSurface/surfaceId"))
                    .and_then(Value::as_str)
                {
                    handles.remove(surface);
                }
                let token = if let Some(handle) = &batch.handle {
                    let surface = handle.surface_id();
                    if let Some((_, previous)) = handles.get(surface)
                        && (previous.scope.route != handle.scope.route
                            || previous.scope.instance != handle.scope.instance
                            || previous.scope.generation != handle.scope.generation)
                    {
                        handles.remove(surface);
                    }
                    if matches!(handles.get(surface), Some((None, _))) {
                        // Skip further deltas for this rejected generation.
                        // Only delivered frames consume a wire sequence number.
                        if subscription.reject(batch.sequence).is_err() { break 1013 }
                        continue;
                    }
                    if !handles.contains_key(surface) {
                        if handles.len() >= MAX_HANDLES || handles.keys().map(String::len).sum::<usize>() + surface.len() > MAX_HANDLE_BYTES { break 1009 }
                        pending_surface = Some(surface.to_owned());
                        handles.insert(surface.into(), (Some(uuid::Uuid::new_v4().simple().to_string()), handle.clone()));
                    }
                    handles.get(surface).and_then(|(token, _)| token.as_deref())
                } else { None };
                // Always wrap service JSON. Service-controlled fields cannot impersonate
                // transport controls, scopes, acknowledgements or image responses.
                delivered += 1;
                if send(&mut writer, json!({"omochi":"images/1","kind":"update", "sequence":delivered,
                    "snapshotEnd":batch.snapshot_end, "handle":token,"message":batch.message.as_deref()})).await.is_err() { break 1001 }
                waiting = Some(batch.sequence);
                deadline = tokio::time::Instant::now() + Duration::from_secs(30);
            }
        }
    };
    subscription.cancel();
    drop(owner);
    let _ = tokio::time::timeout(
        Duration::from_secs(1),
        writer.send(Message::Close(Some(axum::extract::ws::CloseFrame {
            code,
            reason: "session ended".into(),
        }))),
    )
    .await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        dashboards::DashboardStore,
        http::{HttpState, serve},
    };
    use base64::{Engine, engine::general_purpose::STANDARD};
    use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, tungstenite::Message as WireMessage};
    use tokio_util::codec::{FramedRead, FramedWrite, LinesCodec};
    type Socket = WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;
    async fn recv(socket: &mut Socket) -> Value {
        let message = tokio::time::timeout(Duration::from_secs(3), socket.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        serde_json::from_str(message.to_text().unwrap()).unwrap()
    }
    async fn send(socket: &mut Socket, value: Value) {
        socket
            .send(WireMessage::Text(value.to_string().into()))
            .await
            .unwrap();
    }
    async fn reference(socket: &mut Socket, id: u64, handle: &str, uri: &str) -> String {
        send(
            socket,
            json!({"omochi":"images/1","kind":"image","id":id,"handle":handle,"uri":uri}),
        )
        .await;
        let response = recv(socket).await;
        assert_eq!(response["kind"], "image");
        assert_eq!(response["id"], id);
        response["reference"].as_str().unwrap().into()
    }

    async fn connect_browser(
        hub: &Hub,
    ) -> (
        Socket,
        tokio::task::JoinHandle<anyhow::Result<()>>,
        tempfile::TempDir,
    ) {
        connect_ws(hub, true).await
    }

    async fn connect_ws(
        hub: &Hub,
        images: bool,
    ) -> (
        Socket,
        tokio::task::JoinHandle<anyhow::Result<()>>,
        tempfile::TempDir,
    ) {
        let root = tempfile::tempdir().unwrap();
        let (address, server) = serve(
            HttpState {
                hub: hub.clone(),
                dashboards: DashboardStore::open(root.path().join("state")).unwrap(),
                allow_origins: vec![],
                assets: None,
                presets: vec![],
            },
            "127.0.0.1:0".parse().unwrap(),
        )
        .await
        .unwrap();
        let query = if images { "?images=1" } else { "" };
        let (mut socket, _) = tokio_tungstenite::connect_async(format!("ws://{address}/ws{query}"))
            .await
            .unwrap();
        if images {
            assert_eq!(recv(&mut socket).await["kind"], "hello");
        }
        (socket, server, root)
    }

    async fn assert_close(socket: &mut Socket, expected: u16) {
        let message = tokio::time::timeout(Duration::from_secs(3), socket.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let WireMessage::Close(Some(frame)) = message else {
            panic!("expected a WebSocket close frame");
        };
        assert_eq!(u16::from(frame.code), expected);
    }

    async fn oversized_batch_closes_with_capacity_code(snapshot: bool) {
        let hub = Hub::new();
        let (surface, _) = crate::scoped::tests::install(&hub, Default::default()).await;
        let update = json!({"version":"1.0","updateComponents":{"surfaceId":surface,
            "components":[{"id":"root","component":"Text","text":"x".repeat(crate::scoped::MAX_BATCH_BYTES)}]}});
        if snapshot {
            let mut state = hub.state.lock().await;
            let channel = state.channels.values_mut().next().unwrap();
            Arc::make_mut(&mut channel.snapshot).apply(&update).unwrap();
        }
        let (mut socket, server, _root) = connect_browser(&hub).await;
        loop {
            let batch = recv(&mut socket).await;
            assert_eq!(batch["kind"], "update");
            send(
                &mut socket,
                json!({"omochi":"images/1","kind":"ack","sequence":batch["sequence"]}),
            )
            .await;
            if snapshot || batch["snapshotEnd"] == true {
                break;
            }
        }
        if !snapshot {
            let state = hub.state.lock().await;
            let channel = state.channels.values().next().unwrap();
            state.emit(update, Some(channel.scopes[&surface].clone()));
        }
        assert_close(&mut socket, 1009).await;
        hub.shutdown();
        server.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn oversized_snapshot_closes_with_1009() {
        oversized_batch_closes_with_capacity_code(true).await;
    }

    #[tokio::test]
    async fn oversized_incremental_update_closes_with_1009() {
        oversized_batch_closes_with_capacity_code(false).await;
    }

    #[tokio::test]
    async fn fanout_overflow_while_waiting_for_ack_closes_with_1013() {
        let hub = Hub::new();
        let (surface, _) = crate::scoped::tests::install(&hub, Default::default()).await;
        let (mut socket, server, _root) = connect_browser(&hub).await;
        assert_eq!(recv(&mut socket).await["kind"], "update");
        // Keep the first batch unacknowledged so no queued update can be consumed.
        {
            let state = hub.state.lock().await;
            for value in 0..33 {
                state.emit(json!({"version":"1.0","updateDataModel":{"surfaceId":surface,"path":"/value","value":value}}), None);
            }
        }
        assert_close(&mut socket, 1013).await;
        hub.shutdown();
        server.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn image_requests_progress_without_ack_and_ack_releases_the_next_batch() {
        let hub = Hub::new();
        crate::scoped::tests::install(&hub, Default::default()).await;
        let (mut socket, server, _root) = connect_browser(&hub).await;
        let mut batch = recv(&mut socket).await;
        assert_eq!(batch["kind"], "update");
        assert!(batch["message"].get("createSurface").is_some());
        for id in 0..3 {
            // A real control response is the synchronization point. An update
            // interleaved before this response would violate the ACK boundary.
            send(&mut socket, json!({"omochi":"images/1","kind":"image","id":id,"handle":"invalid","uri":"https://example.com/a.png"})).await;
            assert_eq!(
                recv(&mut socket).await,
                json!({"omochi":"images/1","kind":"image","id":id,"error":"Image scope expired"})
            );
            let previous = batch["sequence"].as_u64().unwrap();
            send(
                &mut socket,
                json!({"omochi":"images/1","kind":"ack","sequence":previous}),
            )
            .await;
            batch = recv(&mut socket).await;
            assert_eq!(batch["kind"], "update");
            assert_eq!(batch["sequence"], previous + 1);
            match id {
                0 => assert!(batch["message"].get("updateComponents").is_some()),
                1 => assert!(batch["message"].get("updateDataModel").is_some()),
                _ => assert_eq!(batch["snapshotEnd"], true),
            }
        }
        socket.close(None).await.unwrap();
        hub.shutdown();
        server.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn malformed_action_is_rejected_even_without_a_live_generation() {
        let hub = Hub::new();
        let (mut socket, server, _root) = connect_browser(&hub).await;
        assert_eq!(recv(&mut socket).await["snapshotEnd"], true);
        send(
            &mut socket,
            json!({"version":"1.0","action":{"surfaceId":"deleted"}}),
        )
        .await;
        assert_close(&mut socket, 1002).await;
        hub.shutdown();
        server.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn rejected_surface_loses_its_handle_without_stalling_a_sibling() {
        for queued_delete in [false, true] {
            check_rejected_surface(queued_delete).await;
        }
    }

    async fn check_rejected_surface(queued_delete: bool) {
        let (sdk, bridge) = tokio::io::duplex(65536);
        let (input, output) = tokio::io::split(bridge);
        let (hub, backend) = Hub::attach_stdio(input, output);
        let (input, output) = tokio::io::split(sdk);
        let mut input = FramedRead::new(input, LinesCodec::new());
        let mut output = FramedWrite::new(output, LinesCodec::new());
        let (mut socket, server, _root) = connect_browser(&hub).await;
        let reply = |kind: &str, sequence: u64| json!({"omochi":"images/1","kind":kind,"sequence":sequence});
        let create = |id: &str| json!({"version":"1.0","createSurface":{"surfaceId":id,"catalogId":"test","components":[{"id":"go","component":"Button"}]}});
        let update = |id: &str| json!({"version":"1.0","updateDataModel":{"surfaceId":id,"path":"/items","value":[0]}});
        let click = |id: &str| json!({"version":"1.0","action":{"surfaceId":id,"sourceComponentId":"go","name":"click","timestamp":"2026-12-17T00:00:00Z","context":{}}});
        assert_eq!(recv(&mut socket).await["snapshotEnd"], true);
        send(&mut socket, reply("ack", 1)).await;
        for (sequence, frame) in [(2, create("a")), (3, create("b")), (4, update("a"))] {
            output.send(frame.to_string()).await.unwrap();
            let batch = recv(&mut socket).await;
            assert_eq!(batch["message"], frame);
            if sequence < 4 {
                send(&mut socket, reply("ack", sequence)).await;
            }
        }
        let delete = json!({"version":"1.0","deleteSurface":{"surfaceId":"a"}});
        // Observe the service queue independently of the stalled browser.
        let mut events = hub.subscribe().await.events;
        for frame in [update("a"), update("b")]
            .into_iter()
            .chain(queued_delete.then(|| delete.clone()))
        {
            output.send(frame.to_string()).await.unwrap();
            events.recv().await.unwrap();
        }
        send(&mut socket, reply("reject", 4)).await;
        let next = recv(&mut socket).await;
        assert_eq!(next["sequence"], 5);
        assert_eq!(next["message"], update("b"));
        send(&mut socket, reply("ack", 5)).await;
        send(&mut socket, click("a")).await;
        send(&mut socket, click("b")).await;
        let line = tokio::time::timeout(Duration::from_secs(3), input.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(serde_json::from_str::<Value>(&line).unwrap(), click("b"));
        for (sequence, frame) in [(6, delete), (7, create("a"))] {
            if sequence != 6 || !queued_delete {
                output.send(frame.to_string()).await.unwrap();
            }
            assert_eq!(recv(&mut socket).await["message"], frame);
            send(&mut socket, reply("ack", sequence)).await;
        }
        send(&mut socket, click("a")).await;
        let line = tokio::time::timeout(Duration::from_secs(3), input.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(serde_json::from_str::<Value>(&line).unwrap(), click("a"));
        socket.close(None).await.unwrap();
        hub.shutdown();
        backend.await.unwrap().unwrap();
        server.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn plain_ws_renews_before_delivering_a_reused_surface_id() {
        let (sdk, bridge) = tokio::io::duplex(65536);
        let (input, output) = tokio::io::split(bridge);
        let (hub, backend) = Hub::attach_stdio(input, output);
        let (input, output) = tokio::io::split(sdk);
        let mut input = FramedRead::new(input, LinesCodec::new());
        let mut output = FramedWrite::new(output, LinesCodec::new());
        let mut updates = hub.subscribe().await.events;
        let create = json!({"version":"1.0","createSurface":{"surfaceId":"main","catalogId":"test","components":[{"id":"go","component":"Button"}]}});
        let action = |name: &str| json!({"version":"1.0","action":{"surfaceId":"main","sourceComponentId":"go","name":name,"timestamp":"2026-12-17T00:00:00Z","context":{}}});
        output.send(create.to_string()).await.unwrap();
        updates.recv().await.unwrap();
        let (mut socket, server, _root) = connect_ws(&hub, false).await;
        assert_eq!(
            recv(&mut socket).await["createSurface"]["surfaceId"],
            "main"
        );
        let delete = json!({"version":"1.0","deleteSurface":{"surfaceId":"main"}});
        output.send(delete.to_string()).await.unwrap();
        updates.recv().await.unwrap();
        while recv(&mut socket).await != delete {}
        // The old connection must never be allowed to act on the new generation.
        output.send(create.to_string()).await.unwrap();
        updates.recv().await.unwrap();
        send(&mut socket, action("stale")).await;
        assert_close(&mut socket, 1012).await;
        let (mut fresh, second, _root2) = connect_ws(&hub, false).await;
        assert_eq!(recv(&mut fresh).await["createSurface"]["surfaceId"], "main");
        send(&mut fresh, action("current")).await;
        let line = tokio::time::timeout(Duration::from_secs(3), input.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&line).unwrap(),
            action("current")
        );
        fresh.close(None).await.unwrap();
        hub.shutdown();
        backend.await.unwrap().unwrap();
        server.await.unwrap().unwrap();
        second.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn absent_deletes_do_not_overflow_a_stalled_stdio_subscription() {
        let (sdk, input) = tokio::io::duplex(65536);
        let (hub, backend) = Hub::attach_stdio(input, tokio::io::sink());
        let mut output = FramedWrite::new(sdk, LinesCodec::new());
        let mut events = hub.subscribe().await.events;
        output
            .send(
                json!({"version":"1.0","createSurface":{"surfaceId":"B","catalogId":"test"}})
                    .to_string(),
            )
            .await
            .unwrap();
        events.recv().await.unwrap();
        let (mut socket, server, _root) = connect_browser(&hub).await;
        let mut batch = recv(&mut socket).await;
        for _ in 0..33 {
            output
                .send(json!({"version":"1.0","deleteSurface":{"surfaceId":"A"}}).to_string())
                .await
                .unwrap();
        }
        let update = json!({"version":"1.0","updateDataModel":{"surfaceId":"B","path":"/status","value":"ready"}});
        output.send(update.to_string()).await.unwrap();
        assert_eq!(*events.recv().await.unwrap(), update);
        loop {
            send(
                &mut socket,
                json!({"omochi":"images/1","kind":"ack","sequence":batch["sequence"]}),
            )
            .await;
            batch = recv(&mut socket).await;
            if batch["message"] == update {
                break;
            }
        }
        socket.close(None).await.unwrap();
        hub.shutdown();
        backend.await.unwrap().unwrap();
        server.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn browser_and_stdio_actions_cannot_follow_a_reused_id() {
        let (sdk, bridge) = tokio::io::duplex(65536);
        let (input, output) = tokio::io::split(bridge);
        let (hub, backend) = Hub::attach_stdio(input, output);
        let (input, output) = tokio::io::split(sdk);
        let mut input = FramedRead::new(input, LinesCodec::new());
        let mut output = FramedWrite::new(output, LinesCodec::new());
        let mut updates = hub.subscribe().await.events;
        let create = json!({"version":"1.0","createSurface":{"surfaceId":"main","catalogId":"test","components":[{"id":"go","component":"Button"}]}});
        let action = |name: &str| json!({"version":"1.0","action":{"surfaceId":"main","sourceComponentId":"go","name":name,"timestamp":"2026-12-17T00:00:00Z","context":{}}});
        output.send(create.to_string()).await.unwrap();
        updates.recv().await.unwrap();
        let (mut socket, server, _root) = connect_browser(&hub).await;
        let mut batch = recv(&mut socket).await;
        // Stall the first ACK while the service replaces the same Surface.
        for update in [
            json!({"version":"1.0","deleteSurface":{"surfaceId":"main"}}),
            create,
        ] {
            output.send(update.to_string()).await.unwrap();
            updates.recv().await.unwrap();
        }
        send(&mut socket, action("stale")).await;
        loop {
            send(
                &mut socket,
                json!({"omochi":"images/1","kind":"ack","sequence":batch["sequence"]}),
            )
            .await;
            batch = recv(&mut socket).await;
            if batch["message"].get("createSurface").is_some() {
                break;
            }
        }
        send(&mut socket, action("before-ack")).await;
        send(
            &mut socket,
            json!({"omochi":"images/1","kind":"ack","sequence":batch["sequence"]}),
        )
        .await;
        send(&mut socket, action("current")).await;
        let read = async |input: &mut FramedRead<_, LinesCodec>| {
            let line = tokio::time::timeout(Duration::from_secs(3), input.next())
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            serde_json::from_str::<Value>(&line).unwrap()
        };
        assert_eq!(read(&mut input).await, action("current"));
        // On the current-thread runtime the writer cannot poll between the
        // enqueue and the uncontended state update simulating a replacement.
        hub.action(action("queued")).await.unwrap();
        {
            let mut state = hub.standalone.as_ref().unwrap().state.try_lock().unwrap();
            let scope = state.scopes.get_mut("main").unwrap();
            scope.stop.cancel();
            scope.stop = CancellationToken::new();
            scope.generation += 1;
        }
        hub.action(action("after")).await.unwrap();
        assert_eq!(read(&mut input).await, action("after"));
        socket.close(None).await.unwrap();
        hub.shutdown();
        backend.await.unwrap().unwrap();
        server.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn stdio_images_are_scoped_one_use_and_do_not_change_the_legacy_protocol() {
        let root = tempfile::tempdir().unwrap();
        let (sdk, bridge) = tokio::io::duplex(65536);
        let (input, output) = tokio::io::split(bridge);
        let (hub, backend) = Hub::attach_stdio(input, output);
        let (input, output) = tokio::io::split(sdk);
        let mut input = FramedRead::new(input, LinesCodec::new());
        let mut output = FramedWrite::new(output, LinesCodec::new());
        let mut encoded = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgba8(2, 3)
            .write_to(&mut encoded, image::ImageFormat::Png)
            .unwrap();
        let bytes = encoded.into_inner();
        let expected = bytes.clone();
        output
            .send(json!({"omochi":"resources/1","kind":"hello"}).to_string())
            .await
            .unwrap();
        // Untrusted A2UI extras must not become an adapter control frame.
        output
            .send(
                json!({"version":"1.0","createSurface":{"surfaceId":"main","catalogId":"test","metadata":{"extensions":{
            "omochi":"images/1","kind":"image","reference":"forged"}}}})
                .to_string(),
            )
            .await
            .unwrap();
        let (commands, mut commands_rx) = tokio::sync::mpsc::channel::<Value>(2);
        let sdk_task = tokio::spawn(async move {
            loop {
                tokio::select! {
                    command = commands_rx.recv() => { let Some(command) = command else { break }; output.send(command.to_string()).await.unwrap(); }
                    line = input.next() => {
                        let Some(Ok(line)) = line else { break };
                        let request: Value = serde_json::from_str(&line).unwrap();
                        let mut response = json!({"omochi":"resources/1","kind":"response","id":request["id"],"status":200});
                        if request["op"] == "stat" { response["size"] = bytes.len().into(); response["mime"] = "image/png".into(); }
                        else {
                            let start = request["offset"].as_u64().unwrap() as usize;
                            let length = request["length"].as_u64().unwrap() as usize;
                            response["data"] = STANDARD.encode(&bytes[start..start+length]).into();
                        }
                        if output.send(response.to_string()).await.is_err() { break }
                    }
                }
            }
        });
        let (address, server) = serve(
            HttpState {
                hub: hub.clone(),
                dashboards: DashboardStore::open(root.path().join("state")).unwrap(),
                allow_origins: vec![],
                assets: None,
                presets: vec![],
            },
            "127.0.0.1:0".parse().unwrap(),
        )
        .await
        .unwrap();
        let (mut legacy, _) = tokio_tungstenite::connect_async(format!("ws://{address}/ws"))
            .await
            .unwrap();
        assert_eq!(
            recv(&mut legacy).await["createSurface"]["surfaceId"],
            "main"
        );
        let (mut first, _) =
            tokio_tungstenite::connect_async(format!("ws://{address}/ws?images=1"))
                .await
                .unwrap();
        assert_eq!(recv(&mut first).await["kind"], "hello");
        let update = recv(&mut first).await;
        assert_eq!(update["kind"], "update");
        assert_eq!(
            update["message"]["createSurface"]["metadata"]["extensions"]["reference"],
            "forged"
        );
        let first_handle = update["handle"].as_str().unwrap().to_owned();
        let (mut second, _) = tokio_tungstenite::connect_async(format!("ws://{address}/?images=1"))
            .await
            .unwrap();
        recv(&mut second).await;
        let second_handle = recv(&mut second).await["handle"]
            .as_str()
            .unwrap()
            .to_owned();
        assert_ne!(first_handle, second_handle);
        send(&mut second, json!({"omochi":"images/1","kind":"image","id":0,"handle":first_handle,"uri":"https://example.com/a.png"})).await;
        assert_eq!(recv(&mut second).await["error"], "Image scope expired");
        let uri = format!("omochi://resources/{}", "a".repeat(32));
        let id = reference(&mut first, 1, &first_handle, &uri).await;
        let _ = rustls::crypto::ring::default_provider().install_default();
        let client = reqwest::Client::new();
        let url = format!("http://{address}/images/{id}");
        assert_eq!(
            client
                .get(&url)
                .header("Origin", "https://attacker.example")
                .send()
                .await
                .unwrap()
                .status(),
            403
        );
        assert_eq!(client.head(&url).send().await.unwrap().status(), 405);
        assert_eq!(
            client
                .get(format!("{url}?url=https://example.com/a.png"))
                .send()
                .await
                .unwrap()
                .status(),
            404
        );
        let response = client.get(&url).send().await.unwrap();
        assert_eq!(response.status(), 200);
        assert_eq!(response.headers()["content-type"], "image/png");
        assert_eq!(response.headers()["cache-control"], "no-store");
        assert_eq!(response.headers()["x-omochi-image-width"], "2");
        assert_eq!(
            response.bytes().await.unwrap().as_ref(),
            expected.as_slice()
        );
        assert_eq!(client.get(&url).send().await.unwrap().status(), 410);
        let forbidden = reference(
            &mut second,
            1,
            &second_handle,
            "https://127.0.0.1/private?secret=hidden",
        )
        .await;
        let response = client
            .get(format!("http://{address}/images/{forbidden}"))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 422);
        assert!(!response.text().await.unwrap().contains("hidden"));
        let stale = reference(&mut first, 2, &first_handle, &uri).await;
        commands
            .send(json!({"version":"1.0","deleteSurface":{"surfaceId":"main"}}))
            .await
            .unwrap();
        assert!(recv(&mut legacy).await.get("deleteSurface").is_some());
        // The browser is still stalled on its first ACK: revocation precedes UI delivery.
        assert_eq!(
            client
                .get(format!("http://{address}/images/{stale}"))
                .send()
                .await
                .unwrap()
                .status(),
            410
        );
        first.close(None).await.unwrap();
        second.close(None).await.unwrap();
        legacy.close(None).await.unwrap();
        hub.shutdown();
        backend.await.unwrap().unwrap();
        server.await.unwrap().unwrap();
        drop(commands);
        sdk_task.await.unwrap();
    }

    #[tokio::test]
    async fn references_expire_and_owner_disposal_cancels_active_reads() {
        let hub = Hub::new();
        crate::scoped::tests::install(&hub, std::path::PathBuf::new()).await;
        let mut subscription = hub.subscribe_browser().await.unwrap();
        let handle = subscription
            .next_batch()
            .await
            .unwrap()
            .handle
            .clone()
            .unwrap();
        let refs = References::default();
        let reference = refs
            .issue("owner", 1, &handle, "https://example.com/a.png")
            .await
            .unwrap();
        let cancel = refs.entries.lock().unwrap()[&reference].stop.clone();
        refs.entries
            .lock()
            .unwrap()
            .get_mut(&reference)
            .unwrap()
            .expires = Instant::now() - Duration::from_secs(1);
        assert!(
            fetch(
                refs.clone(),
                Request::builder()
                    .uri(format!("/images/{reference}"))
                    .body(Body::empty())
                    .unwrap()
            )
            .await
            .is_err()
        );
        refs.issue("owner", 2, &handle, "https://example.com/b.png")
            .await
            .unwrap();
        assert!(cancel.is_cancelled());
        let active = refs
            .entries
            .lock()
            .unwrap()
            .values()
            .next()
            .unwrap()
            .stop
            .clone();
        refs.remove_owner("another-owner");
        assert!(!active.is_cancelled());
        refs.remove_owner("owner");
        assert!(active.is_cancelled());
        assert!(refs.entries.lock().unwrap().is_empty());
        subscription.cancel();
        assert!(
            refs.issue("owner", 3, &handle, "https://example.com/c.png")
                .await
                .is_err()
        );
    }
}
