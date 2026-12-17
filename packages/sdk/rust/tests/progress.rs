use omochi_ui::{App, CallbackTransport, Error, Result, Tab, TextOptions, Ui};
use serde_json::{Value, json};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use tokio::sync::Notify;

fn text(ui: &mut Ui, value: &str, key: &str) -> Result<()> {
    ui.text_with(
        value,
        TextOptions {
            key: Some(key.into()),
            ..Default::default()
        },
    )
}

#[tokio::test]
async fn tabs_match_shared_fixture() {
    let fixture: Value =
        serde_json::from_str(include_str!("../../../../spec/fixtures/tabs.json")).unwrap();
    let mut app = App::new("Second".to_string());
    app.surface("main", |ui, title| {
        let first: fn(&mut Ui) -> Result<()> = |ui| text(ui, "A", "first");
        let second: fn(&mut Ui) -> Result<()> = |ui| text(ui, "B", "second");
        ui.tabs(
            Some("tabs".into()),
            vec![
                Tab {
                    title: "First".into(),
                    content: first,
                },
                Tab {
                    title: title.clone().into(),
                    content: second,
                },
            ],
        )
    })
    .unwrap();
    let mut runtime = app.build();
    assert_eq!(
        runtime.render("main").await.unwrap()[1]["updateComponents"]["components"],
        fixture["initialComponents"]
    );
    assert_eq!(
        runtime.update(|s| *s = "Renamed".into()).await.unwrap(),
        vec![json!({
            "version": "1.0", "updateComponents": { "surfaceId": "main", "components": fixture["afterUpdateComponents"] }
        })]
    );
}

#[tokio::test]
async fn sends_progress_before_completion_and_returns_it_once() {
    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let sent = Arc::new(Mutex::new(Vec::<Value>::new()));
    let mut app = App::new("idle".to_string());
    for id in ["one", "two"] {
        app.surface(id, |ui, s| text(ui, s, "status")).unwrap();
    }
    let (e, r) = (entered.clone(), release.clone());
    app.action::<(), _, _>("work", move |_, ctx| {
        let (e, r) = (e.clone(), r.clone());
        async move {
            ctx.update(|s| *s = "working".into()).await?;
            e.notify_one();
            r.notified().await;
            ctx.update(|s| *s = "done".into()).await?;
            ctx.update(|_| {}).await?;
            Ok(())
        }
    })
    .unwrap();
    let output = sent.clone();
    let transport = CallbackTransport::new(
        move |m| {
            output.lock().unwrap().push(m);
            async { Ok(()) }
        },
        || async { Ok(None) },
    );
    let mut runtime = app.build();
    runtime.start_with(transport).await.unwrap();
    sent.lock().unwrap().clear();
    let observer = async {
        entered.notified().await;
        let messages = sent.lock().unwrap();
        assert_eq!(messages.len(), 2);
        assert_eq!(
            messages[0]["updateComponents"]["components"][0]["text"],
            "working"
        );
        release.notify_one();
    };
    let (messages, ()) = tokio::time::timeout(std::time::Duration::from_secs(3), async {
        tokio::join!(runtime.invoke("work", Value::Null), observer)
    })
    .await
    .unwrap();
    let messages = messages.unwrap();
    assert_eq!(messages, *sent.lock().unwrap());
    assert_eq!(messages.len(), 4);
}

#[tokio::test]
async fn concurrent_context_updates_produce_separate_offline_diffs() {
    let mut app = App::new(0);
    app.surface("main", |ui, s| text(ui, &s.to_string(), "value"))
        .unwrap();
    app.action::<(), _, _>("work", |_, ctx| async move {
        let (a, b) = tokio::join!(ctx.update(|s| *s = 1), ctx.update(|s| *s = 2));
        a?;
        b?;
        Ok(())
    })
    .unwrap();
    let mut runtime = app.build();
    runtime.render("main").await.unwrap();
    let messages = tokio::time::timeout(
        std::time::Duration::from_secs(3),
        runtime.invoke("work", Value::Null),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(
        messages
            .iter()
            .map(|m| m["updateComponents"]["components"][0]["text"].clone())
            .collect::<Vec<_>>(),
        vec![json!("1"), json!("2")]
    );
}

#[tokio::test]
async fn handler_completion_drains_publications_and_rejects_late_updates() {
    for fail_handler in [false, true] {
        let update_task = Arc::new(Mutex::new(None));
        let saved_context = Arc::new(Mutex::new(None));
        let mut app = App::new(0);
        app.surface("main", |ui, s| text(ui, &s.to_string(), "value"))
            .unwrap();
        let (task, context) = (update_task.clone(), saved_context.clone());
        app.action::<(), _, _>("work", move |_, ctx| {
            let (task, context) = (task.clone(), context.clone());
            async move {
                *context.lock().unwrap() = Some(ctx.clone());
                let mut update = Box::pin(async move { ctx.update(|s| *s = 1).await });
                // Queue the publication in this poll, then complete the handler
                // before the runtime has another chance to receive the request.
                assert!(futures::poll!(update.as_mut()).is_pending());
                *task.lock().unwrap() = Some(tokio::spawn(update));
                if fail_handler {
                    Err(Error::Protocol("action failed".into()))
                } else {
                    Ok(())
                }
            }
        })
        .unwrap();
        let sent = Arc::new(Mutex::new(Vec::new()));
        let output = sent.clone();
        let transport = CallbackTransport::new(
            move |message| {
                output.lock().unwrap().push(message);
                async { Ok(()) }
            },
            || async { Ok(None) },
        );
        let mut runtime = app.build();
        runtime.start_with(transport).await.unwrap();
        sent.lock().unwrap().clear();

        let result = runtime.invoke("work", Value::Null).await;
        let expected = vec![json!({
            "version": "1.0",
            "updateComponents": {"surfaceId": "main", "components": [
                {"id": "x76616c7565", "component": "Text", "text": "1"}
            ]}
        })];
        assert_eq!(*sent.lock().unwrap(), expected);
        if fail_handler {
            assert!(matches!(result, Err(Error::Protocol(ref s)) if s == "action failed"));
        } else {
            assert_eq!(result.unwrap(), expected);
        }
        let task = update_task.lock().unwrap().take().unwrap();
        task.await.unwrap().unwrap();
        let context = saved_context.lock().unwrap().take().unwrap();
        assert!(matches!(
            context.update(|s| *s = 2).await,
            Err(Error::Declaration(ref s)) if s == "action has already completed"
        ));
        assert_eq!(runtime.read(|s| *s).await, 1);
        assert_eq!(runtime.app_revision(), 1);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn handler_completion_waits_for_an_accepted_mutation_to_publish() {
    let entered = Arc::new(Notify::new());
    let release = Arc::new(std::sync::Barrier::new(2));
    let update_task = Arc::new(Mutex::new(None));
    let mut app = App::new(0);
    app.surface("main", |ui, s| text(ui, &s.to_string(), "value"))
        .unwrap();
    let (notification, barrier, task) = (entered.clone(), release.clone(), update_task.clone());
    app.action::<(), _, _>("work", move |_, ctx| {
        let (notification, barrier, task) = (notification.clone(), barrier.clone(), task.clone());
        async move {
            let (started, mutation_started) = tokio::sync::oneshot::channel();
            *task.lock().unwrap() = Some(tokio::spawn(async move {
                ctx.update(|s| {
                    *s = 1;
                    started.send(()).unwrap();
                    notification.notify_one();
                    barrier.wait();
                })
                .await
            }));
            mutation_started.await.unwrap();
            Ok(())
        }
    })
    .unwrap();
    let mut runtime = app.build();
    runtime.render("main").await.unwrap();
    let messages = {
        let mut invocation = Box::pin(runtime.invoke("work", Value::Null));
        assert!(futures::poll!(invocation.as_mut()).is_pending());
        entered.notified().await;
        // The handler is now ready, but its mutation has not enqueued publication.
        let completion = futures::poll!(invocation.as_mut());
        release.wait();
        assert!(
            completion.is_pending(),
            "invocation completed before its mutation"
        );
        tokio::time::timeout(std::time::Duration::from_secs(3), invocation)
            .await
            .unwrap()
            .unwrap()
    };
    assert_eq!(messages.len(), 1);
    assert_eq!(
        messages[0]["updateComponents"]["components"][0]["text"],
        "1"
    );
    let task = update_task.lock().unwrap().take().unwrap();
    task.await.unwrap().unwrap();
    assert_eq!(runtime.app_revision(), 1);
}

#[tokio::test]
async fn errors_propagate_without_rollback_or_hanging() {
    let mut app = App::new(0);
    app.surface("main", |ui, s| text(ui, &s.to_string(), "value"))
        .unwrap();
    app.action::<(), _, _>("fail", |_, ctx| async move {
        ctx.update(|s| *s = 1).await?;
        Err(Error::Protocol("action failed".into()))
    })
    .unwrap();
    app.action::<(), _, _>("set", |_, ctx| async move { ctx.update(|s| *s += 1).await })
        .unwrap();
    let fail = Arc::new(AtomicBool::new(false));
    let flag = fail.clone();
    let transport = CallbackTransport::new(
        move |_| {
            let fail = flag.load(Ordering::SeqCst);
            async move {
                if fail {
                    Err(Error::Transport("send failed".into()))
                } else {
                    Ok(())
                }
            }
        },
        || async { Ok(None) },
    );
    let mut runtime = app.build();
    runtime.start_with(transport).await.unwrap();
    assert!(
        runtime
            .invoke("fail", Value::Null)
            .await
            .unwrap_err()
            .to_string()
            .contains("action failed")
    );
    assert_eq!(runtime.read(|s| *s).await, 1);
    fail.store(true, Ordering::SeqCst);
    let error = tokio::time::timeout(
        std::time::Duration::from_secs(3),
        runtime.invoke("set", Value::Null),
    )
    .await
    .unwrap()
    .unwrap_err();
    assert!(error.to_string().contains("send failed"));
    fail.store(false, Ordering::SeqCst);
    assert_eq!(runtime.invoke("set", Value::Null).await.unwrap().len(), 1);
}
