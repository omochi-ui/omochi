//! Wire-level capacity regression: two Gateway controllers, independent service streams.
use super::*;
use tokio::net::UnixStream;
use tokio::{net::UnixListener, sync::mpsc, task::JoinSet};

type Update = (String, Arc<Value>);
struct Fixture {
    stop: CancellationToken,
    task: JoinHandle<()>,
}
impl Fixture {
    async fn start(
        path: PathBuf,
        node: String,
        delay: Duration,
        updates: broadcast::Sender<Update>,
        actions: mpsc::Sender<(String, Value)>,
        opens: Arc<Mutex<Vec<String>>>,
    ) -> Self {
        let listener = UnixListener::bind(path).unwrap();
        let stop = CancellationToken::new();
        let cancel = stop.clone();
        let task = tokio::spawn(async move {
            let mut tasks = JoinSet::new();
            loop {
                let socket = tokio::select! {
                    _=cancel.cancelled()=>break,
                    socket=listener.accept()=>socket.unwrap().0,
                };
                let node = node.clone();
                let updates = updates.subscribe();
                let actions = actions.clone();
                let opens = opens.clone();
                tasks.spawn(async move {
                    let _ = serve_stream(socket, node, delay, updates, actions, opens).await;
                });
            }
            tasks.shutdown().await;
        });
        Self { stop, task }
    }
    async fn close(self) {
        self.stop.cancel();
        self.task.await.unwrap();
    }
}
async fn serve_stream(
    socket: UnixStream,
    node: String,
    delay: Duration,
    mut updates: broadcast::Receiver<Update>,
    actions: mpsc::Sender<(String, Value)>,
    opens: Arc<Mutex<Vec<String>>>,
) -> Result<()> {
    let (mut reader, mut writer) = socket.into_split();
    match read_frame::<_, OpenStream>(&mut reader)
        .await?
        .context("header")?
    {
        OpenStream::Control { .. } => {
            write_frame(
                &mut writer,
                &Control::Hello {
                    node_id: node,
                    name: "capacity fixture".into(),
                    protocol: VERSION,
                },
            )
            .await?;
            tokio::time::sleep(delay).await;
            let services = (0..6)
                .map(|i| Service {
                    id: format!("app{i}"),
                    name: format!("App {i}"),
                    generation: 1,
                    icon: None,
                })
                .collect();
            write_frame(&mut writer, &Control::Services { services }).await?;
            while let Some(Control::Ping { id }) = read_frame(&mut reader).await? {
                write_frame(&mut writer, &Control::Pong { id }).await?;
            }
        }
        OpenStream::Service { service, .. } => {
            let route = format!("{node}~{service}");
            opens.lock().await.push(route.clone());
            write_frame(&mut writer, &ServiceFrame::SnapshotStart).await?;
            write_frame(&mut writer,&ServiceFrame::Message { message:json!({"version":"1.0","createSurface":{"surfaceId":"main","catalogId":"test","components":[{"id":"root","component":"Button"}]}}) }).await?;
            write_frame(&mut writer, &ServiceFrame::SnapshotEnd).await?;
            loop {
                // Keep partial action reads intact while injecting updates.
                let action = read_frame::<_, Value>(&mut reader);
                tokio::pin!(action);
                let action = loop {
                    tokio::select! {
                        action=&mut action=>break action?,
                        update=updates.recv()=>{
                            let (target,message)=update?;
                            if target==route {
                                write_frame(&mut writer,&ServiceFrame::Message { message:(*message).clone() }).await?;
                            }
                        }
                    }
                };
                let Some(action) = action else {
                    break;
                };
                actions.send((route.clone(), action)).await?;
            }
        }
        _ => bail!("unexpected stream"),
    }
    Ok(())
}
async fn wait_for(hub: &Hub, predicate: impl Fn(&[Value]) -> bool) -> Vec<Value> {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let services = hub.services().await;
            if predicate(&services) {
                return services;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("capacity state")
}

#[tokio::test]
async fn two_gateway_streams_admit_eight_stably_and_withdraw_only_the_oversized_service() {
    let dir = tempfile::tempdir().unwrap();
    let ids = ["a".repeat(64), "b".repeat(64)];
    let hub = Hub::embedded();
    hub.capacity
        .as_ref()
        .unwrap()
        .gateways(&ids.iter().cloned().collect());
    let (updates, _) = broadcast::channel::<Update>(16);
    let (actions, mut received) = mpsc::channel(4);
    let opens = Arc::new(Mutex::new(Vec::new()));
    let mut fixtures = Vec::new();
    let mut attached = Vec::new();
    for (index, id) in ids.iter().enumerate() {
        let path = dir.path().join(format!("{index}.sock"));
        fixtures.push(
            Fixture::start(
                path.clone(),
                id.clone(),
                Duration::from_millis(if index == 0 { 30 } else { 0 }),
                updates.clone(),
                actions.clone(),
                opens.clone(),
            )
            .await,
        );
        let hub = hub.clone();
        let id = id.clone();
        attached.push(tokio::spawn(async move {
            hub.run_until(
                Connection::Local(omochi_local::LocalEndpoint::Unix { path }),
                Some(id),
                false,
                hub.stop.child_token(),
            )
            .await
        }));
    }
    let services = wait_for(&hub, |services| {
        services.len() == 12
            && services
                .iter()
                .filter(|s| s["status"] == "connected")
                .count()
                == 8
    })
    .await;
    let expected: Vec<_> = ids
        .iter()
        .flat_map(|id| (0..6).map(move |i| format!("{id}~app{i}")))
        .take(8)
        .collect();
    let admitted: Vec<_> = services
        .iter()
        .filter(|s| s["status"] == "connected")
        .map(|s| s["id"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(admitted, expected);
    assert!(
        services
            .iter()
            .filter(|s| s["status"] == "error")
            .all(|s| s["detail"] == "service capacity reached")
    );
    let bad = format!("{}~app0", ids[0]);
    let mut events = hub.subscribe().await.events;
    // The next event must be the first create, even for a sender that
    // forwards redundant deletes.
    updates
        .send((
            bad.clone(),
            Arc::new(json!({"version":"1.0","deleteSurface":{"surfaceId":"absent"}})),
        ))
        .unwrap();
    // Six independently valid 3 MiB Surface models exceed one service's 16 MiB
    // retained snapshot. Neither a whole wire frame nor a single model is oversized.
    for index in 0..6 {
        updates.send((bad.clone(),Arc::new(json!({"version":"1.0","createSurface":{"surfaceId":format!("large{index}"),"catalogId":"test"}})))).unwrap();
        updates.send((bad.clone(),Arc::new(json!({"version":"1.0","updateDataModel":{"surfaceId":format!("large{index}"),"path":"/","value":{"payload":"x".repeat(3*1024*1024)}}})))).unwrap();
    }
    // Keep the burst intact. Verify that the first 15 MiB were admitted,
    // bounding each wait for progress separately from the final withdrawal.
    for index in 0..5 {
        let surface = format!("{bad}/large{index}");
        for kind in ["createSurface", "updateDataModel"] {
            let message = tokio::time::timeout(Duration::from_secs(10), events.recv())
                .await
                .unwrap_or_else(|_| panic!("timed out waiting for {kind} on {surface}"))
                .unwrap();
            assert_eq!(message[kind]["surfaceId"], surface);
        }
    }
    drop(events);
    wait_for(&hub, |services| {
        services
            .iter()
            .any(|s| s["id"] == bad && s["detail"] == "snapshot capacity reached")
            && services
                .iter()
                .filter(|s| s["status"] == "connected")
                .count()
                == 8
    })
    .await;
    assert_eq!(
        opens
            .lock()
            .await
            .iter()
            .filter(|route| **route == bad)
            .count(),
        1
    );
    let healthy = format!("{}~app1/main", ids[0]);
    let mut subscription = hub.subscribe_scoped().await.unwrap();
    let handle = loop {
        let batch = subscription.next_batch().await.unwrap();
        subscription.acknowledge(batch.sequence).unwrap();
        if let Some(handle) = &batch.handle
            && handle.surface_id() == healthy
        {
            break handle.clone();
        }
        assert!(!batch.snapshot_end, "healthy service disappeared");
    };
    handle
        .action(json!({"version":"1.0","action":{"sourceComponentId":"root","timestamp":"2026-12-17T01:00:00Z","context":{},"name":"click"}}))
        .await
        .unwrap();
    let (route, action) = tokio::time::timeout(Duration::from_secs(3), received.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(route, format!("{}~app1", ids[0]));
    assert_eq!(action["action"]["surfaceId"], "main");
    drop(subscription);
    hub.shutdown();
    for task in attached {
        task.await.unwrap().unwrap();
    }
    for fixture in fixtures {
        fixture.close().await;
    }
    assert!(hub.services().await.is_empty());
}

// A valid Gateway frame can grow past the /ws limit when the Hub adds its
// route. A new subscription to this fixture always returns a small snapshot.
#[cfg(feature = "browser")]
#[tokio::test]
async fn plain_hub_retries_only_the_route_that_exceeded_live_or_replay_capacity() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("plain.sock");
    let node = "a".repeat(64);
    let route = format!("{node}~app0");
    let other = format!("{node}~app1");
    let hub = Hub::new();
    let (updates, _) = broadcast::channel::<Update>(16);
    let (actions, _received) = mpsc::channel(4);
    let opens = Arc::new(Mutex::new(Vec::new()));
    let fixture = Fixture::start(
        path.clone(),
        node.clone(),
        Duration::ZERO,
        updates.clone(),
        actions,
        opens.clone(),
    )
    .await;
    let client = hub.clone();
    let attached = tokio::spawn(async move {
        client
            .run_until(
                Connection::Local(omochi_local::LocalEndpoint::Unix { path }),
                Some(node),
                true,
                client.stop.child_token(),
            )
            .await
    });
    wait_for(&hub, |services| services.len() == 6).await;
    let mut browser = hub.subscribe_browser().await.unwrap();
    for case in ["inline", "merged", "images"] {
        let send = |target: &str, value| {
            updates.send((target.to_owned(), Arc::new(value))).unwrap();
        };
        if case == "images" {
            // Fits both the Gateway and the routed /ws body. It is the
            // additional scope of an image subscription that overflows.
            let update = json!({"version":"1.0","updateDataModel":{
                "surfaceId":"large","path":"/","value":{"a":"x".repeat(4_194_087)}
            }});
            omochi_protocol::session::validate_service_message_frame(&update).unwrap();
            let routed = routing::prefix(&route, update.clone()).unwrap();
            assert!(serde_json::to_vec(&routed).unwrap().len() < omochi_protocol::MAX_FRAME_BYTES);
            send(
                &route,
                json!({"version":"1.0","createSurface":{"surfaceId":"large","catalogId":"test"}}),
            );
            send(&route, update);
        } else if case == "inline" {
            let mut message = json!({"version":"1.0","createSurface":{
                "surfaceId":"large","catalogId":"test",
                "components":[{"id":"root","component":"Text","text":"x".repeat(2 * 1024 * 1024)}],
                "dataModel":{"text":""}
            }});
            let frame = ServiceFrame::Message {
                message: message.clone(),
            };
            let available =
                omochi_protocol::MAX_FRAME_BYTES - serde_json::to_vec(&frame).unwrap().len();
            message["createSurface"]["dataModel"]["text"] = "x".repeat(available).into();
            omochi_protocol::session::validate_service_message_frame(&message).unwrap();
            send(&route, message);
        } else {
            send(
                &route,
                json!({"version":"1.0","createSurface":{"surfaceId":"large","catalogId":"test"}}),
            );
            for path in ["/a", "/b"] {
                send(
                    &route,
                    json!({"version":"1.0","updateDataModel":{
                        "surfaceId":"large","path":path,"value":"x".repeat(2_097_088)
                    }}),
                );
            }
        }
        tokio::time::timeout(Duration::from_secs(10), async {
            let mut retracted = false;
            let mut recovered = false;
            let mut sibling_received = false;
            while !recovered || !sibling_received {
                let batch = if case == "images" {
                    browser.next_batch().await.unwrap()
                } else {
                    browser.next_plain_frame().await.unwrap()
                };
                browser.acknowledge(batch.sequence).unwrap();
                if batch.snapshot {
                    continue;
                }
                let message = batch.message.as_deref().unwrap();
                if message["deleteSurface"]["surfaceId"] == format!("{route}/main") {
                    retracted = true;
                    send(
                        &other,
                        json!({"version":"1.0","createSurface":{
                            "surfaceId":format!("sibling-{case}"),"catalogId":"test"
                        }}),
                    );
                }
                if message["createSurface"]["surfaceId"] == format!("{route}/main") {
                    assert!(retracted);
                    recovered = true;
                }
                if message["createSurface"]["surfaceId"] == format!("{other}/sibling-{case}") {
                    sibling_received = true;
                }
            }
        })
        .await
        .expect("same generation should recover after the route shrinks");
        wait_for(&hub, |services| {
            services.len() == 6 && services.iter().all(|s| s["status"] == "connected")
        })
        .await;
        let fresh = hub.subscribe().await;
        for expected in [format!("{route}/main"), format!("{other}/sibling-{case}")] {
            assert!(
                fresh
                    .snapshot
                    .iter()
                    .any(|m| m["createSurface"]["surfaceId"] == expected)
            );
        }
    }
    let opened = opens.lock().await.clone();
    assert_eq!(opened.iter().filter(|s| **s == route).count(), 4);
    assert_eq!(opened.iter().filter(|s| **s == other).count(), 1);
    hub.shutdown();
    attached.await.unwrap().unwrap();
    fixture.close().await;
}
