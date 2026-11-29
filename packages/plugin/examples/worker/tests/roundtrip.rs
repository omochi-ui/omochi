use omochi_plugin::Connection;
use omochi_renderer_core::{Item, Panel};
use omochi_ui::{App, CallbackTransport, Text};
use std::{process::Stdio, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncWriteExt, duplex},
    process::Command,
    sync::Mutex,
    time::{sleep, timeout},
};

async fn wait_for(panel: &mut Panel, connection: &mut Connection, surface: &str, expected: &str) {
    timeout(Duration::from_secs(5), async {
        loop {
            while let Some(update) = connection.next_update().unwrap() {
                panel.apply(&update).unwrap();
                if panel
                    .items(surface)
                    .iter()
                    .any(|item| matches!(item, Item::Text { text } if text == expected))
                {
                    return;
                }
            }
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("plugin update timed out")
}

#[tokio::test]
async fn standard_sdk_startup_reaches_the_panel() {
    let mut app = App::new(());
    app.surface("main", |ui, _| ui.add(Text::new("Ready")))
        .unwrap();
    let (output, reader) = duplex(8192);
    let output = Arc::new(Mutex::new(output));
    let transport = CallbackTransport::new(
        move |message| {
            let output = output.clone();
            async move {
                output
                    .lock()
                    .await
                    .write_all(format!("{message}\n").as_bytes())
                    .await?;
                Ok(())
            }
        },
        std::future::pending,
    );
    let mut runtime = app.build();
    let mut connection = Connection::attach(reader, tokio::io::sink(), || {});
    let mut panel = Panel::default();
    tokio::select! {
        result = runtime.start_with(transport) => panic!("unexpected SDK exit: {result:?}"),
        () = wait_for(&mut panel, &mut connection, "main", "Ready") => {}
    }
    runtime.shutdown().await;
}

#[tokio::test]
async fn a_child_pushes_progress_accepts_run_and_retires_its_connection() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_omochi-example-plugin"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut connection = Connection::attach(
        child.stdout.take().unwrap(),
        child.stdin.take().unwrap(),
        || {},
    );
    let mut panel = Panel::default();
    wait_for(&mut panel, &mut connection, "main", "Ready").await;
    wait_for(&mut panel, &mut connection, "progress", "Progress: 0/10").await;
    wait_for(&mut panel, &mut connection, "progress", "Progress: 1/10").await;
    assert!(
        !panel
            .items("progress")
            .iter()
            .any(|item| matches!(item, Item::Button { .. }))
    );
    let action = panel.action("main", "action:run").unwrap();
    connection.send_action(&action).unwrap();
    wait_for(&mut panel, &mut connection, "main", "Done").await;
    child.kill().await.unwrap();
    timeout(Duration::from_secs(2), async {
        while connection.next_update().is_ok() {
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert!(connection.send_action(&action).is_err());
}
