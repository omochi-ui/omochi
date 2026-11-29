//! One host-supplied duplex JSON-lines connection per A2UI producer.

use futures_util::{SinkExt, StreamExt};
use serde_json::Value;
use std::io;
use tokio::{
    io::{AsyncRead, AsyncWrite},
    sync::{mpsc, watch},
    task::JoinHandle,
};
use tokio_util::codec::{FramedRead, FramedWrite, LinesCodec};

const MAX_FRAME: usize = 4 * 1024 * 1024;
const QUEUE_DEPTH: usize = 16;

/// The host owns the plugin lifetime and provides the two streams and UI wakeup.
/// Drop the connection and its renderer state when either process or stream ends.
pub struct Connection {
    updates: mpsc::Receiver<Value>,
    actions: mpsc::Sender<String>,
    stopped: watch::Receiver<Option<String>>,
    task: JoinHandle<()>,
}

impl Connection {
    /// Must be called in a Tokio runtime. Inputs are LF-delimited A2UI JSON.
    pub fn attach(
        reader: impl AsyncRead + Send + Unpin + 'static,
        writer: impl AsyncWrite + Send + Unpin + 'static,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        let (updates_tx, updates) = mpsc::channel(QUEUE_DEPTH);
        let (actions, mut actions_rx) = mpsc::channel::<String>(QUEUE_DEPTH);
        let (stopped_tx, stopped) = watch::channel(None);
        let task = tokio::spawn(async move {
            let read = async {
                let mut input = FramedRead::new(reader, LinesCodec::new_with_max_length(MAX_FRAME));
                while let Some(frame) = input.next().await {
                    let line = frame.map_err(io::Error::other)?;
                    let update: Value = serde_json::from_str(&line)?;
                    // The SDK advertises its resource channel before the first surface.
                    if update["omochi"] == "resources/1" && update["kind"] == "hello" {
                        continue;
                    }
                    updates_tx.send(update).await.map_err(io::Error::other)?;
                    wake();
                }
                Err::<(), _>(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "plugin output closed",
                ))
            };
            let write = async {
                let mut output = FramedWrite::new(writer, LinesCodec::new());
                while let Some(action) = actions_rx.recv().await {
                    // A host retaining an Action after WouldBlock can retry as soon as
                    // this slot is available, even if the pipe write itself must wait.
                    wake();
                    output.send(action).await.map_err(io::Error::other)?;
                }
                Ok::<(), io::Error>(())
            };
            let reason = tokio::select! {
                result = read => result,
                result = write => result,
            };
            stopped_tx.send_replace(Some(
                reason
                    .err()
                    .map_or_else(|| "connection closed".into(), |e| e.to_string()),
            ));
            wake();
        });
        Self {
            updates,
            actions,
            stopped,
            task,
        }
    }

    fn check_open(&self) -> io::Result<()> {
        if let Some(reason) = self.stopped.borrow().as_deref() {
            return Err(io::Error::new(io::ErrorKind::BrokenPipe, reason.to_owned()));
        }
        Ok(())
    }

    /// Nonblocking. Once disconnected, discard any queued updates.
    pub fn next_update(&mut self) -> io::Result<Option<Value>> {
        self.check_open()?;
        match self.updates.try_recv() {
            Ok(value) => Ok(Some(value)),
            Err(mpsc::error::TryRecvError::Empty) => Ok(None),
            Err(mpsc::error::TryRecvError::Disconnected) => Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "connection closed",
            )),
        }
    }

    /// Route a renderer-produced Action to this connection's producer only.
    pub fn send_action(&self, action: &Value) -> io::Result<()> {
        self.check_open()?;
        if !matches!(action["version"].as_str(), Some("v0.9" | "v0.9.1"))
            || !action["action"].is_object()
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "expected v0.9 or v0.9.1 Action",
            ));
        }
        let line = serde_json::to_string(action)?;
        if line.len() > MAX_FRAME {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Action exceeds 4 MiB",
            ));
        }
        self.actions.try_send(line).map_err(|err| match err {
            mpsc::error::TrySendError::Full(_) => {
                io::Error::new(io::ErrorKind::WouldBlock, "plugin action queue full")
            }
            mpsc::error::TrySendError::Closed(_) => {
                io::Error::new(io::ErrorKind::BrokenPipe, "plugin connection closed")
            }
        })
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.task.abort();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncWriteExt, duplex};

    #[tokio::test]
    async fn freed_action_capacity_wakes_an_idle_host() {
        let (_plugin_output, reader) = duplex(32);
        let (writer, _plugin_input) = duplex(1);
        let wakeup = std::sync::Arc::new(tokio::sync::Notify::new());
        let notify = wakeup.clone();
        let connection = Connection::attach(reader, writer, move || notify.notify_one());
        let action = serde_json::json!({"version":"v0.9","action":{"name":"run"}});
        for _ in 0..QUEUE_DEPTH {
            connection.send_action(&action).unwrap();
        }
        assert_eq!(
            connection.send_action(&action).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        tokio::time::timeout(std::time::Duration::from_secs(2), wakeup.notified())
            .await
            .unwrap();
        connection.send_action(&action).unwrap();
    }

    #[tokio::test]
    async fn malformed_input_retires_already_buffered_updates() {
        let (mut plugin, reader) = duplex(1024);
        let (writer, _plugin_input) = duplex(1024);
        let mut connection = Connection::attach(reader, writer, || {});
        plugin.write_all(b"{}\ninvalid\n").await.unwrap();
        connection.stopped.changed().await.unwrap();
        assert!(connection.next_update().is_err());
        let action = serde_json::json!({"version":"v0.9","action":{"name":"run"}});
        assert!(connection.send_action(&action).is_err());
    }
}
