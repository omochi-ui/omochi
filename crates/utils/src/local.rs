//! Native utility publication using the existing SDK manifest and JSONL contract.
use anyhow::Result;
use futures_util::{SinkExt, StreamExt};
use omochi_local::{LocalEndpoint, LocalRuntime};
use omochi_protocol::{MAX_FRAME_BYTES, fanout, queue};
use omochi_ui::{A2uiSnapshot, LocalServerOptions};
use serde_json::Value;
use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::{
    sync::{Mutex, Semaphore, mpsc},
    task::{JoinHandle, JoinSet},
};
use tokio_util::{
    codec::{Framed, LinesCodec},
    sync::CancellationToken,
};

struct State {
    snapshot: A2uiSnapshot,
    events: fanout::Sender,
}
impl State {
    fn publish(&mut self, message: &Value) -> Result<()> {
        let absent_delete = message["version"] == "1.0"
            && message
                .pointer("/deleteSurface/surfaceId")
                .and_then(Value::as_str)
                .is_some_and(|id| self.snapshot.version(id).is_none());
        self.snapshot.apply(message)?;
        if !absent_delete {
            self.events.send(Arc::new(message.clone()))?;
        }
        Ok(())
    }
}

struct PendingAction {
    message: Value,
    generation: Option<u64>,
}

pub struct LocalTransport {
    state: Arc<Mutex<State>>,
    input: mpsc::Receiver<queue::Entry<PendingAction>>,
    pending: Option<queue::Entry<PendingAction>>,
    stop: CancellationToken,
    task: Option<JoinHandle<()>>,
    endpoint: LocalEndpoint,
}
impl LocalTransport {
    pub async fn bind(options: LocalServerOptions) -> Result<Self> {
        omochi_local::validate_service_id(&options.service_id)?;
        let root = LocalRuntime::prepare(options.runtime_dir)?;
        let publication = root
            .publish(
                &options.service_id,
                options.name.as_deref().unwrap_or(&options.service_id),
                options.icon,
            )
            .await?;
        let endpoint = publication.endpoint().clone();
        let (events, _) = fanout::channel(32, fanout::DEFAULT_BYTES);
        let state = Arc::new(Mutex::new(State {
            snapshot: A2uiSnapshot::new(),
            events,
        }));
        let (sender, input) = queue::channel(8, queue::DEFAULT_BYTES, MAX_FRAME_BYTES);
        let stop = CancellationToken::new();
        let shared = state.clone();
        let cancellation = stop.clone();
        let task = tokio::spawn(async move {
            let clients = Arc::new(Semaphore::new(16));
            let mut tasks = JoinSet::new();
            loop {
                tokio::select! {
                    _ = cancellation.cancelled() => break,
                    _ = tasks.join_next(), if !tasks.is_empty() => {},
                    result = publication.accept() => {
                        let Ok(stream) = result else { break; };
                        let Ok(permit) = clients.clone().try_acquire_owned() else { continue; };
                        let state = shared.clone(); let input = sender.clone(); let stop = cancellation.clone();
                        tasks.spawn(async move {
                            let _permit = permit;
                            tokio::select! { _ = stop.cancelled() => {}, _ = connection(stream, state, input) => {} }
                        });
                    }
                }
            }
            publication.stop().await;
            tasks.abort_all();
            while tasks.join_next().await.is_some() {}
            drop(publication);
        });
        Ok(Self {
            state,
            input,
            pending: None,
            stop,
            task: Some(task),
            endpoint,
        })
    }
    pub fn endpoint(&self) -> &LocalEndpoint {
        &self.endpoint
    }
    pub async fn send(&mut self, message: &Value) -> Result<()> {
        self.state.lock().await.publish(message)
    }
    pub async fn receive(&mut self) -> Result<Option<Value>> {
        loop {
            if self.pending.is_none() {
                let Some(entry) = self.input.recv().await else {
                    return Ok(None);
                };
                // Publisher can select a command while we wait for the lock.
                // Keep both the action and its byte permit until we can commit.
                self.pending = Some(entry);
            }
            let state = self.state.lock().await;
            let (pending, _charge) = self.pending.take().unwrap().into_parts();
            if pending.generation == state.snapshot.client_generation(&pending.message) {
                return Ok(Some(pending.message));
            }
        }
    }
    pub async fn close(&mut self) {
        self.stop.cancel();
        // Keep the handle until completion so cancelling close can be retried.
        if let Some(task) = self.task.as_mut() {
            let _ = task.await;
        }
        self.task.take();
        self.pending = None;
        self.input.close();
    }
}
impl Drop for LocalTransport {
    fn drop(&mut self) {
        self.stop.cancel();
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}
async fn connection(
    stream: impl tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
    state: Arc<Mutex<State>>,
    input: queue::Sender<PendingAction>,
) -> Result<()> {
    let (snapshot, watermark, mut events) = {
        let state = state.lock().await;
        (
            state.snapshot.messages(),
            state.snapshot.generation_watermark(),
            state.events.subscribe(),
        )
    };
    let (mut writer, mut reader) =
        Framed::new(stream, LinesCodec::new_with_max_length(MAX_FRAME_BYTES)).split();
    for message in snapshot {
        tokio::time::timeout(Duration::from_secs(5), writer.send(message.to_string())).await??;
    }
    // Replay and the live cursor are captured together. A gap ends the
    // connection, so each complete create advances this peer by exactly one.
    let delivered = AtomicU64::new(watermark);
    let write = async {
        // JSONL has no generation acknowledgement. Like the Gateway, require
        // a fresh subscription before reusing an ID because part of an old
        // click may still be in the reader's buffer.
        let mut retired = std::collections::HashSet::new();
        let mut retired_bytes = 0;
        loop {
            let message = events.recv().await?;
            if let Some(id) = message
                .pointer("/deleteSurface/surfaceId")
                .and_then(Value::as_str)
            {
                if retired.insert(id.to_owned()) {
                    retired_bytes += id.len();
                }
                if retired.len() > 1024 || retired_bytes > 64 * 1024 {
                    return Ok::<(), anyhow::Error>(());
                }
            }
            if message
                .pointer("/createSurface/surfaceId")
                .and_then(Value::as_str)
                .is_some_and(|id| retired.contains(id))
            {
                return Ok(());
            }
            tokio::time::timeout(Duration::from_secs(5), writer.send(message.to_string()))
                .await??;
            if message.get("createSurface").is_some() {
                delivered.fetch_add(1, Ordering::Relaxed);
            }
        }
    };
    let read = async {
        while let Some(line) = reader.next().await {
            let line = line?;
            if line.trim().is_empty() {
                continue;
            }
            let value: Value = serde_json::from_str(&line)?;
            if value.get("action").is_some() {
                // Capture delivery before awaiting the publisher lock: the writer
                // may finish another frame while this action waits.
                let observed = delivered.load(Ordering::Relaxed);
                let state = state.lock().await;
                let generation = state.snapshot.client_generation(&value);
                if generation.is_some_and(|generation| generation > observed) {
                    // The old action may have a different catalog or source.
                    // Validate its envelope without consulting its replacement.
                    if A2uiSnapshot::new().is_expired_client(&value) {
                        continue;
                    }
                    anyhow::bail!("invalid client frame");
                }
                if state.snapshot.is_expired_client(&value) {
                    continue;
                }
                state.snapshot.check_client(&value, None)?;
                input.try_send(
                    PendingAction {
                        message: value,
                        generation,
                    },
                    line.len(),
                )?;
            }
        }
        Ok::<(), anyhow::Error>(())
    };
    tokio::select! { result = write => result, result = read => result }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use omochi_ui::LocalServerTransport;
    use std::{
        fs,
        os::unix::fs::{MetadataExt, PermissionsExt},
    };
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::UnixStream;

    fn private_root() -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        fs::set_permissions(root.path(), fs::Permissions::from_mode(0o700)).unwrap();
        root
    }

    #[test]
    fn releasing_ownership_does_not_wait_for_inherited_file_descriptions() {
        let root = private_root();
        let owner = ServiceLock::acquire(root.path(), "shared").unwrap();
        // dup and fork both retain the same open file description. Keep that
        // reference alive deterministically, as a child would before exec closes
        // its CLOEXEC descriptors, without relying on subprocess scheduling.
        let inherited = owner.0.file().try_clone().unwrap();
        assert!(ServiceLock::acquire(root.path(), "shared").is_err());
        drop(owner);
        let successor = ServiceLock::acquire(root.path(), "shared").unwrap();
        drop(inherited);
        assert!(ServiceLock::acquire(root.path(), "shared").is_err());
        drop(successor);
        ServiceLock::acquire(root.path(), "shared").unwrap();
    }

    #[tokio::test]
    async fn sdk_and_utility_share_the_persistent_lock_and_allow_successors_after_close() {
        let root = private_root();
        let options = LocalServerOptions::new("shared").with_runtime_dir(root.path());
        let lock_path = root.path().join(".svc-shared.lock~");
        let mut utility = LocalTransport::bind(options.clone()).await.unwrap();
        let lock_metadata = fs::metadata(&lock_path).unwrap();
        assert_eq!(lock_metadata.mode() & 0o777, 0o600);
        let inode = (lock_metadata.dev(), lock_metadata.ino());
        assert!(LocalServerTransport::bind(options.clone()).await.is_err());
        assert!(LocalTransport::bind(options.clone()).await.is_err());
        utility.close().await;

        let mut sdk = LocalServerTransport::bind(options.clone()).await.unwrap();
        utility.close().await;
        drop(utility);
        assert!(LocalTransport::bind(options.clone()).await.is_err());
        UnixStream::connect(sdk.socket_path()).await.unwrap();
        assert!(root.path().join("svc-shared~/manifest.json").exists());
        sdk.close().await;

        let mut successor = LocalTransport::bind(options).await.unwrap();
        drop(sdk);
        UnixStream::connect(successor.socket_path()).await.unwrap();
        successor.close().await;
        let metadata = fs::metadata(lock_path).unwrap();
        assert_eq!((metadata.dev(), metadata.ino()), inode);
    }

    #[tokio::test]
    async fn shared_lock_excludes_sdk_and_utility_before_a_socket_exists() {
        let root = private_root();
        omochi_local::LocalRuntime::prepare(Some(root.path().to_path_buf())).unwrap();
        let lock = ServiceLock::acquire(root.path(), "shared").unwrap();
        let options = LocalServerOptions::new("shared").with_runtime_dir(root.path());
        assert!(LocalTransport::bind(options.clone()).await.is_err());
        assert!(LocalServerTransport::bind(options.clone()).await.is_err());
        assert!(!root.path().join("shared").exists());
        drop(lock);
        let mut transport = LocalTransport::bind(options).await.unwrap();
        transport.close().await;
    }

    #[tokio::test]
    async fn cancelled_close_keeps_ownership_until_listener_and_files_are_cleaned() {
        use std::{future::Future, task::Context};
        let root = private_root();
        let options = LocalServerOptions::new("shared").with_runtime_dir(root.path());
        let mut transport = LocalTransport::bind(options.clone()).await.unwrap();
        let mut closing = Box::pin(transport.close());
        assert!(
            closing
                .as_mut()
                .poll(&mut Context::from_waker(std::task::Waker::noop()))
                .is_pending()
        );
        drop(closing);
        // The current-thread supervisor has not processed cancellation yet.
        assert!(LocalTransport::bind(options.clone()).await.is_err());
        assert!(LocalServerTransport::bind(options.clone()).await.is_err());
        assert!(root.path().join("svc-shared~/manifest.json").exists());
        transport.close().await;
        assert!(!root.path().join("shared").exists());
        let mut successor = LocalTransport::bind(options).await.unwrap();
        drop(transport);
        UnixStream::connect(successor.socket_path()).await.unwrap();
        successor.close().await;
    }

    #[tokio::test]
    async fn aborted_supervisor_retracts_publication_before_releasing_ownership() {
        let root = private_root();
        let options = LocalServerOptions::new("shared").with_runtime_dir(root.path());
        let mut transport = LocalTransport::bind(options.clone()).await.unwrap();
        let task = transport.task.take().unwrap();
        task.abort();
        drop(transport);
        assert!(LocalTransport::bind(options.clone()).await.is_err());
        assert!(task.await.unwrap_err().is_cancelled());
        assert!(!root.path().join("shared").exists());
        let mut successor = LocalServerTransport::bind(options).await.unwrap();
        successor.close().await;
    }

    /// Driven by tests/sdk/socket_ownership.py using stdin/stdout barriers.
    #[tokio::test]
    #[ignore]
    async fn ownership_process_fixture() {
        use std::io::Write;
        let root = std::env::var_os("OMOCHI_OWNER_ROOT");
        let announce = |message| {
            println!("OWNER {message}");
            std::io::stdout().flush().unwrap();
        };
        let command = || {
            let mut line = String::new();
            assert_ne!(std::io::stdin().read_line(&mut line).unwrap(), 0);
        };
        announce("WAITING");
        command();
        let mut options = LocalServerOptions::new("demo");
        if let Some(root) = root {
            options = options.with_runtime_dir(root);
        }
        let Ok(mut transport) = LocalTransport::bind(options).await else {
            announce("REJECTED");
            return;
        };
        announce("READY");
        command();
        transport.close().await;
        announce("CLOSED");
        command();
        transport.close().await;
    }

    #[tokio::test]
    async fn cancelled_generation_check_preserves_order_and_byte_reservations() {
        use serde_json::json;
        let dir = private_root();
        let options = LocalServerOptions::new("demo").with_runtime_dir(dir.path());
        let mut transport = LocalTransport::bind(options).await.unwrap();
        transport
            .send(&json!({"version":"1.0","createSurface":{"surfaceId":"main","catalogId":"test"}}))
            .await
            .unwrap();
        let (sender, input) = queue::channel(3, 200, 100);
        transport.input = input;
        let shared = transport.state.clone();
        let state = shared.lock().await;
        let action = |name| {
            let message = json!({"action":{"name":name,"surfaceId":"main"}});
            PendingAction {
                generation: state.snapshot.client_generation(&message),
                message,
            }
        };
        sender.try_send(action("A"), 100).unwrap();
        sender.try_send(action("B"), 100).unwrap();
        tokio::select! {
            biased;
            value = transport.receive() => panic!("expected lock contention: {value:?}"),
            () = std::future::ready(()) => {}
        }
        assert_eq!(
            sender.try_send(action("C"), 100),
            Err(queue::SendError::Busy)
        );
        drop(state);
        drop(sender);
        for expected in ["A", "B"] {
            assert_eq!(
                transport.receive().await.unwrap().unwrap()["action"]["name"],
                expected
            );
        }
        assert_eq!(transport.receive().await.unwrap(), None);
        transport.close().await;
    }

    #[tokio::test]
    async fn blocked_writer_rejects_a_click_for_an_undelivered_generation() {
        use serde_json::json;
        use tokio::io::{AsyncBufReadExt, BufReader};

        let scenario = async {
            let create = |id| {
                json!({"version":"1.0","createSurface":{
                    "surfaceId":id,"catalogId":"test","components":[{"id":"root","component":"Button"}]
                }})
            };
            let delete = json!({"version":"1.0","deleteSurface":{"surfaceId":"main"}});
            let click = |id, name| {
                json!({"version":"1.0","action":{
                    "surfaceId":id,"name":name,"sourceComponentId":"root",
                    "timestamp":"2026-12-17T00:00:00Z","context":{}
                }})
            };
            let mut snapshot = A2uiSnapshot::new();
            // Replay omits deleted generations. Its create count is not the watermark.
            for message in [
                create("main"),
                delete.clone(),
                create("main"),
                create("other"),
            ] {
                snapshot.apply(&message).unwrap();
            }
            let (events, _) = fanout::channel(8, 65536);
            let state = Arc::new(Mutex::new(State { snapshot, events }));
            let (input, mut received) = queue::channel(8, 8192, 1024);
            let (server, client) = tokio::io::duplex(512);
            let task = tokio::spawn(connection(server, state.clone(), input));
            let mut client = BufReader::new(client).lines();
            for _ in 0..4 {
                client.next_line().await.unwrap().unwrap();
            }
            let update = json!({"version":"1.0","updateDataModel":{
                "surfaceId":"main","path":"/body","value":"x".repeat(16384)
            }});
            {
                let mut state = state.lock().await;
                for message in [update, delete, create("main")] {
                    state.publish(&message).unwrap();
                }
            }
            // The first frame cannot fit in the duplex buffer. A sibling click
            // proves both incoming frames were processed before we resume reads.
            assert!(!client.get_mut().fill_buf().await.unwrap().is_empty());
            for message in [click("main", "old"), click("other", "sibling")] {
                client
                    .get_mut()
                    .get_mut()
                    .write_all(format!("{message}\n").as_bytes())
                    .await
                    .unwrap();
            }
            let (pending, _) = received.recv().await.unwrap().into_parts();
            assert_eq!(pending.message, click("other", "sibling"));
            // Finish the blocked update and delete. The replacement requires
            // a new subscription even when it fits into the socket buffer.
            for _ in 0..2 {
                client.next_line().await.unwrap().unwrap();
            }
            assert!(client.next_line().await.unwrap().is_none());
            task.await.unwrap().unwrap();
            assert!(received.recv().await.is_none());
        };
        tokio::time::timeout(Duration::from_secs(3), scenario)
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn partial_click_cannot_span_fast_surface_reuse() {
        use serde_json::json;
        let create = json!({"version":"1.0","createSurface":{
            "surfaceId":"main","catalogId":"test","components":[{"id":"root","component":"Button"}]
        }});
        let delete = json!({"version":"1.0","deleteSurface":{"surfaceId":"main"}});
        let click = json!({"version":"1.0","action":{
            "surfaceId":"main","name":"old","sourceComponentId":"root",
            "timestamp":"2026-12-17T00:00:00Z","context":{}
        }});
        let (events, _) = fanout::channel(8, 65536);
        let state = Arc::new(Mutex::new(State {
            snapshot: A2uiSnapshot::new(),
            events,
        }));
        let (input, mut received) = queue::channel(8, 8192, 1024);
        let (server, client) = tokio::io::duplex(4096);
        let mut connection = Box::pin(connection(server, state.clone(), input));
        let mut client = Framed::new(client, LinesCodec::new());
        assert!(futures_util::poll!(&mut connection).is_pending());
        {
            let mut state = state.lock().await;
            state.publish(&delete).unwrap(); // Absent ID, no retirement.
            state.publish(&create).unwrap();
        }
        assert!(futures_util::poll!(&mut connection).is_pending());
        let first = tokio::time::timeout(Duration::from_secs(3), client.next())
            .await
            .unwrap();
        assert_eq!(first.unwrap().unwrap(), create.to_string());

        // Poll the peer with the complete action except its final newline.
        client
            .get_mut()
            .write_all(click.to_string().as_bytes())
            .await
            .unwrap();
        assert!(futures_util::poll!(&mut connection).is_pending());
        {
            let mut state = state.lock().await;
            state.publish(&delete).unwrap();
            state.publish(&create).unwrap();
        }
        client.get_mut().write_all(b"\n").await.unwrap();
        // Both frames would fit. Neither poll order can publish the replacement
        // on this connection or admit the previously buffered action.
        assert!(matches!(
            futures_util::poll!(&mut connection),
            std::task::Poll::Ready(Ok(()))
        ));
        drop(connection);
        assert_eq!(client.next().await.unwrap().unwrap(), delete.to_string());
        assert!(client.next().await.is_none());
        assert!(received.recv().await.is_none());
    }

    #[tokio::test]
    async fn expired_action_keeps_sibling_surface_live() {
        use serde_json::json;
        let dir = tempfile::tempdir().unwrap();
        let options = LocalServerOptions::new("demo").with_runtime_dir(dir.path().join("private"));
        let mut transport = LocalTransport::bind(options).await.unwrap();
        for id in ["a", "b"] {
            transport
                .send(&json!({"version":"1.0","createSurface":{"surfaceId":id,"catalogId":"test","components":[{"id":"root","component":"Button"}]}}))
                .await
                .unwrap();
        }
        let stream = UnixStream::connect(transport.socket_path()).await.unwrap();
        let mut client = Framed::new(stream, LinesCodec::new());
        let read = async |client: &mut Framed<UnixStream, LinesCodec>| {
            let line = tokio::time::timeout(Duration::from_secs(3), client.next())
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            serde_json::from_str::<Value>(&line).unwrap()
        };
        for _ in 0..4 {
            read(&mut client).await;
        }
        let action = |surface: &str, name: &str| {
            json!({"version":"1.0","action":{"name":name,"surfaceId":surface,"sourceComponentId":"root","timestamp":"2026-12-17T00:00:00Z","context":{}}}).to_string()
        };
        client.send(action("a", "queued")).await.unwrap();
        tokio::time::timeout(Duration::from_secs(3), async {
            while transport.input.is_empty() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        transport
            .send(&json!({"version":"1.0","deleteSurface":{"surfaceId":"a"}}))
            .await
            .unwrap();
        assert_eq!(read(&mut client).await["deleteSurface"]["surfaceId"], "a");
        client.send(action("a", "late")).await.unwrap();
        client.send(action("b", "sibling")).await.unwrap();
        tokio::time::timeout(Duration::from_secs(3), async {
            while transport.input.len() < 2 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        let update =
            json!({"version":"1.0","updateDataModel":{"surfaceId":"b","path":"/x","value":2}});
        transport.send(&update).await.unwrap();
        assert_eq!(read(&mut client).await, update);
        transport.send(&json!({"version":"1.0","createSurface":{"surfaceId":"a","catalogId":"test","components":[{"id":"root","component":"Button"}]}})).await.unwrap();
        assert!(
            tokio::time::timeout(Duration::from_secs(3), client.next())
                .await
                .unwrap()
                .is_none()
        );
        let sibling = tokio::time::timeout(Duration::from_secs(3), transport.receive())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(sibling["action"]["surfaceId"], "b");
        let stream = UnixStream::connect(transport.socket_path()).await.unwrap();
        let mut fresh = Framed::new(stream, LinesCodec::new());
        let replay = transport.state.lock().await.snapshot.messages();
        for message in replay {
            assert_eq!(read(&mut fresh).await, message);
        }
        fresh.send(action("a", "fresh")).await.unwrap();
        let next = tokio::time::timeout(Duration::from_secs(3), transport.receive())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(next["action"]["name"], "fresh");
        transport.close().await;
    }

    #[tokio::test]
    async fn a_slow_reader_is_disconnected_after_exceeding_the_byte_budget() {
        let root = tempfile::tempdir().unwrap();
        let options = LocalServerOptions::new("slow").with_runtime_dir(root.path().join("private"));
        let mut transport = LocalTransport::bind(options).await.unwrap();
        transport.send(&serde_json::json!({"version":"1.0","createSurface":{"surfaceId":"main","catalogId":"test","components":[{"id":"root","component":"Button"}]}})).await.unwrap();
        let mut slow = UnixStream::connect(transport.socket_path()).await.unwrap();
        // Receiving an action proves the connection has taken its subscription.
        slow.write_all(
            b"{\"version\":\"1.0\",\"action\":{\"context\":{},\"sourceComponentId\":\"root\",\"timestamp\":\"2026-12-17T01:00:00Z\",\"surfaceId\":\"main\",\"name\":\"ready\"}}\n",
        )
        .await
        .unwrap();
        transport.receive().await.unwrap().unwrap();
        let message = serde_json::json!({"version":"1.0","updateDataModel":{"surfaceId":"main","value":{"text":"x".repeat(1024 * 1024)}}});
        // Fewer than the 32-entry cap: byte pressure alone must cause eviction.
        for _ in 0..20 {
            transport.send(&message).await.unwrap();
        }
        let mut drained = Vec::new();
        tokio::time::timeout(Duration::from_secs(3), slow.read_to_end(&mut drained))
            .await
            .unwrap()
            .unwrap();
        transport.close().await;
    }
    #[tokio::test]
    async fn duplicate_owners_oversized_input_and_idle_clients_are_closed_safely() {
        let root = tempfile::tempdir().unwrap();
        fs::set_permissions(root.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let options = LocalServerOptions::new("native").with_runtime_dir(root.path());
        let mut transport = LocalTransport::bind(options.clone()).await.unwrap();
        assert!(LocalTransport::bind(options).await.is_err());
        let mut oversized = UnixStream::connect(transport.socket_path()).await.unwrap();
        let line = vec![b'x'; MAX_FRAME_BYTES + 1];
        let _ = tokio::time::timeout(Duration::from_secs(5), oversized.write_all(&line))
            .await
            .unwrap();
        let mut byte = [0];
        let result = tokio::time::timeout(Duration::from_secs(5), oversized.read(&mut byte))
            .await
            .unwrap();
        assert!(matches!(result, Ok(0)) || result.is_err());
        transport.send(&serde_json::json!({"version":"1.0","createSurface":{"surfaceId":"main","catalogId":"test","components":[{"id":"root","component":"Button"}]}})).await.unwrap();
        let mut idle = UnixStream::connect(transport.socket_path()).await.unwrap();
        idle.write_all(
            b"{\"version\":\"1.0\",\"action\":{\"context\":{},\"sourceComponentId\":\"root\",\"timestamp\":\"2026-12-17T01:00:00Z\",\"surfaceId\":\"main\",\"name\":\"click\"}}\n",
        )
        .await
        .unwrap();
        assert_eq!(
            transport.receive().await.unwrap().unwrap()["action"]["name"],
            "click"
        );
        let mut idle = Framed::new(idle, LinesCodec::new());
        for _ in 0..2 {
            idle.next().await.unwrap().unwrap();
        }
        let socket = transport.socket_path().to_owned();
        transport.close().await;
        assert!(idle.next().await.is_none());
        assert!(!socket.exists());
        assert!(!root.path().join("svc-native~/manifest.json").exists());
    }
    #[tokio::test]
    async fn refuses_shared_runtime_and_does_not_delete_replaced_manifest() {
        let root = tempfile::tempdir().unwrap();
        fs::set_permissions(root.path(), fs::Permissions::from_mode(0o777)).unwrap();
        let options = LocalServerOptions::new("native").with_runtime_dir(root.path());
        assert!(LocalTransport::bind(options.clone()).await.is_err());
        fs::set_permissions(root.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let mut transport = LocalTransport::bind(options).await.unwrap();
        let directory = root.path().join("svc-native~");
        fs::write(directory.join("replacement"), "replacement").unwrap();
        fs::rename(
            directory.join("replacement"),
            directory.join("manifest.json"),
        )
        .unwrap();
        transport.close().await;
        assert_eq!(
            fs::read_to_string(directory.join("manifest.json")).unwrap(),
            "replacement"
        );
    }
}

#[cfg(all(test, unix))]
struct ServiceLock(omochi_local::files::FileLock);
#[cfg(all(test, unix))]
impl ServiceLock {
    fn acquire(root: &std::path::Path, id: &str) -> std::io::Result<Self> {
        Ok(Self(omochi_local::files::FileLock::acquire(
            &root.join(format!(".svc-{id}.lock~")),
            true,
        )?))
    }
}
#[cfg(all(test, unix))]
trait SocketPath {
    fn socket_path(&self) -> &std::path::Path;
}
#[cfg(all(test, unix))]
impl SocketPath for LocalTransport {
    fn socket_path(&self) -> &std::path::Path {
        match self.endpoint() {
            LocalEndpoint::Unix { path } => path,
            _ => unreachable!(),
        }
    }
}
#[cfg(all(test, unix))]
impl SocketPath for omochi_ui::LocalServerTransport {
    fn socket_path(&self) -> &std::path::Path {
        match self.endpoint() {
            LocalEndpoint::Unix { path } => path,
            _ => unreachable!(),
        }
    }
}
