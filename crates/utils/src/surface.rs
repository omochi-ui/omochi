use crate::{output::OutputBuffer, publisher::Publisher};
use anyhow::Result;
use omochi_ui::{Reconciler, STANDARD_CATALOG, TextOptions, Ui};

// Command output is untrusted text, even when it resembles Markdown images.
struct PlainText(String);

impl omochi_ui::ComponentProps for PlainText {
    const NAME: &'static str = "Text";

    fn into_props(self) -> omochi_ui::JsonObject {
        omochi_ui::JsonObject::from_iter([
            ("text".into(), self.0.into()),
            (
                "metadata".into(),
                serde_json::json!({"extensions":{"omochiMarkdown":false}}),
            ),
        ])
    }
}

pub struct TextSurface {
    reconciler: Reconciler,
    publisher: Publisher,
    name: String,
}
impl TextSurface {
    pub fn new(publisher: Publisher, name: String) -> Self {
        Self {
            reconciler: Reconciler::default(),
            publisher,
            name,
        }
    }
    pub async fn render(&mut self, status: &str, output: &OutputBuffer) -> Result<()> {
        self.render_controls(status, output, &[]).await
    }
    pub async fn render_controls(
        &mut self,
        status: &str,
        output: &OutputBuffer,
        controls: &[(&str, &str)],
    ) -> Result<()> {
        self.render_sections(status, output, controls, &[]).await
    }
    pub async fn render_sections(
        &mut self,
        status: &str,
        output: &OutputBuffer,
        controls: &[(&str, &str)],
        sections: &[(&str, &str, String)],
    ) -> Result<()> {
        let mut ui = Ui::new("main", STANDARD_CATALOG);
        ui.text_with(
            &*self.name,
            TextOptions {
                key: Some("title".into()),
                variant: Some("h3".into()),
            },
        )?;
        let mut actions = omochi_ui::App::new(());
        for (name, label) in controls {
            let action =
                actions.action::<serde_json::Value, _, _>(*name, |_, _| async { Ok(()) })?;
            ui.button(
                *label,
                action.call(serde_json::Value::Null)?,
                omochi_ui::ButtonOptions {
                    key: Some((*name).into()),
                    ..Default::default()
                },
            )?;
        }
        ui.text_with(
            status,
            TextOptions {
                key: Some("status".into()),
                ..Default::default()
            },
        )?;
        ui.component("output", PlainText(output.display_text()))?;
        for (key, title, text) in sections {
            ui.text_with(
                *title,
                TextOptions {
                    key: Some(format!("{key}-title")),
                    variant: Some("h4".into()),
                },
            )?;
            ui.component(*key, PlainText(text.clone()))?;
        }
        let messages = self.reconciler.render(ui.build())?;
        if !messages.is_empty() {
            self.publisher.publish(messages).await?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_output_disables_markdown_image_detection() {
        let mut ui = Ui::new("main", STANDARD_CATALOG);
        let log = "![log](report.png) **failed**";
        ui.component("output", PlainText(log.into())).unwrap();
        let messages = Reconciler::default().render(ui.build()).unwrap();
        let text = &messages[1]["updateComponents"]["components"][0];
        assert_eq!(text["text"], log);
        assert_eq!(text["@metadata"]["extensions"]["omochiMarkdown"], false);
    }
}
