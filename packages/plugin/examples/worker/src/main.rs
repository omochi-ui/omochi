use omochi_ui::{App, Button, StdioTransport, Text, Transport};
use std::time::Duration;

struct State {
    status: &'static str,
    steps: u8,
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> omochi_ui::Result<()> {
    let mut app = App::new(State {
        status: "Ready",
        steps: 0,
    });
    let run = app.action::<(), _, _>("run", |(), ctx| async move {
        eprintln!("plugin received Run");
        ctx.update(|state| state.status = "Done").await
    })?;
    app.surface("main", move |ui, state| {
        ui.add(Text::new(state.status).key("status"))?;
        ui.add(Button::new("Run").on_press(run.call(())?))
    })?;
    app.surface("progress", |ui, state| {
        ui.add(Text::new(format!("Progress: {}/10", state.steps)).key("steps"))
    })?;
    let mut runtime = app.build();
    let mut io = StdioTransport::new();
    for surface in ["main", "progress"] {
        for message in runtime.render(surface).await? {
            io.send(&message).await?;
        }
    }
    let period = Duration::from_millis(600);
    let mut timer = tokio::time::interval_at(tokio::time::Instant::now() + period, period);
    let mut steps = 0;
    loop {
        let updates = tokio::select! {
            action = io.receive() => {
                let Some(action) = action? else { break };
                runtime.handle(action).await?
            }
            _ = timer.tick(), if steps < 10 => {
                steps += 1;
                runtime.update(|state| state.steps = steps).await?
            }
        };
        for message in updates {
            io.send(&message).await?;
        }
    }
    io.stop_receiving().await;
    Ok(())
}
