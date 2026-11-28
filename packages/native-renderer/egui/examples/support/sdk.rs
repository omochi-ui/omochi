use omochi_ui::{App, Button, Runtime, Text};

pub fn app() -> omochi_ui::Result<Runtime<String>> {
    let mut app = App::new(String::from("Ready"));
    let run = app.action::<String, _, _>("run", |input, ctx| async move {
        ctx.update(move |status| *status = input).await
    })?;
    app.surface("main", move |ui, status| {
        let next = ui.local("next", String::from("Done"))?;
        ui.add(Text::new(status.clone()).key("status"))?;
        ui.add(Button::new("Run").on_press(run.call(next.value())?))
    })?;
    Ok(app.build())
}
