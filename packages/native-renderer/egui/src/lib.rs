mod inputs;
mod layout;
mod media;

use egui::{Color32, Frame, Id, Response, RichText, Ui, UiBuilder};
use omochi_renderer_core::Node;
pub use omochi_renderer_core::{Item, Panel};
use serde_json::Value;

fn string<'a>(node: &'a Node, key: &str) -> &'a str {
    node.props[key].as_str().unwrap_or_default()
}

fn accessible(response: &Response, node: &Node) {
    use egui::accesskit::Live;
    response.ctx.accesskit_node_builder(response.id, |a| {
        let props = &node.props["accessibility"];
        if props["hidden"] == true {
            a.set_hidden();
        } else if let Some(mode) = props["live"].as_str() {
            a.set_live(match mode {
                "polite" => Live::Polite,
                "assertive" => Live::Assertive,
                _ => Live::Off,
            });
        }
        // egui uses the painted caption as the button's default label.
        // Suppress that fallback while retaining an explicit button label.
        if node.kind == "Button"
            && node
                .children
                .first()
                .is_some_and(|child| child.props["accessibility"]["hidden"] == true)
        {
            a.clear_label();
        }
        if let Some(label) = props["label"].as_str().or(node.props["label"].as_str()) {
            a.set_label(label);
        }
        if let Some(description) = props["description"]
            .as_str()
            .or(node.props["description"].as_str())
        {
            a.set_description(description);
        }
    });
}

/// Place a catalog surface at the current host cursor and return emitted action envelopes.
/// Give the enclosing UI a stable scope ID if the mount can move between frames.
pub fn show(ui: &mut Ui, panel: &Panel, surface_id: &str) -> Vec<Value> {
    let mut view = View {
        panel,
        surface: surface_id,
        actions: Vec::new(),
        mount: ui.unique_id(),
    };
    let root = panel.tree(surface_id);
    let theme = panel.theme(surface_id);
    if root.is_some() || theme["agentDisplayName"].is_string() || theme["iconUrl"].is_string() {
        ui.push_id(surface_id, |ui| {
            view.mount = ui.unique_id();
            if let Some(color) = theme["primaryColor"]
                .as_str()
                .and_then(|s| Color32::from_hex(s).ok())
            {
                ui.visuals_mut().selection.bg_fill = color;
                ui.visuals_mut().hyperlink_color = color;
            }
            let name = theme["agentDisplayName"].as_str().filter(|s| !s.is_empty());
            let icon_url = theme["iconUrl"].as_str().filter(|s| !s.is_empty());
            if name.is_some() || icon_url.is_some() {
                ui.horizontal(|ui| {
                    if let Some(url) = icon_url {
                        let icon = Node {
                            id: String::new(),
                            key: String::new(),
                            view_generation: 0,
                            kind: "Image".into(),
                            props: serde_json::json!({"url":url,"variant":"icon","fit":"contain"}),
                            children: Vec::new(),
                            enabled: true,
                            errors: Vec::new(),
                            notices: Vec::new(),
                        };
                        media::show(ui, &icon, view.mount.with("agent-icon"));
                    }
                    if let Some(name) = name {
                        ui.strong(name);
                    }
                });
            }
            if let Some(root) = &root {
                view.draw(ui, root);
            }
        });
    }
    view.actions
}

struct View<'a> {
    panel: &'a Panel,
    surface: &'a str,
    actions: Vec<Value>,
    mount: Id,
}
impl View<'_> {
    fn draw(&mut self, ui: &mut Ui, node: &Node) {
        if node.kind == "Missing" {
            return;
        }
        let id = self.mount.with(node.view_key());
        let r = ui.scope_builder(UiBuilder::new().scope_id(id), |ui| {
            let margin = match node.kind.as_str() {
                "Row" | "Column" | "List" | "Modal" | "Tabs" => 0,
                _ => 4,
            };
            Frame::NONE.inner_margin(margin).show(ui, |ui| {
                let response = self.widget(ui, node, id);
                if let Some(r) = response {
                    accessible(&r, node);
                }
                for error in &node.errors {
                    ui.colored_label(ui.visuals().error_fg_color, error);
                }
                for notice in &node.notices {
                    ui.label(&notice.message);
                }
            })
        });
        accessible(&r.response, node);
    }

    fn widget(&mut self, ui: &mut Ui, node: &Node, id: Id) -> Option<Response> {
        let children = &node.children;
        match node.kind.as_str() {
            "Text" => return Some(text_widget(ui, node, |ui, label| ui.label(label))),
            "Button" => {
                let r = self.button(ui, node, node.enabled);
                if r.clicked()
                    && let Ok(Some(action)) = self.panel.activate_instance(self.surface, &node.key)
                {
                    self.actions.push(action);
                }
                return Some(r);
            }
            "Row" | "Column" => self.flex(ui, node, node.kind == "Row", false),
            "List" => {
                let horizontal = string(node, "direction") == "horizontal";
                let scroll = if horizontal {
                    egui::ScrollArea::horizontal()
                } else {
                    egui::ScrollArea::vertical()
                };
                scroll
                    .id_salt(id)
                    .auto_shrink([false, true])
                    .show(ui, |ui| self.flex(ui, node, horizontal, true));
            }
            "Card" => {
                Frame::group(ui.style())
                    .inner_margin(12)
                    .corner_radius(8)
                    .show(ui, |ui| {
                        if let Some(child) = children.first() {
                            self.draw(ui, child);
                        }
                    });
            }
            "Divider" => {
                let line = egui::Separator::default();
                return Some(ui.add(if string(node, "axis") == "vertical" {
                    line.vertical()
                } else {
                    line.horizontal()
                }));
            }
            "Tabs" => {
                let mut selected = ui
                    .data(|d| d.get_temp::<usize>(id))
                    .unwrap_or_default()
                    .min(children.len().saturating_sub(1));
                ui.horizontal_wrapped(|ui| {
                    for (i, tab) in node.props["tabs"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .enumerate()
                    {
                        ui.selectable_value(
                            &mut selected,
                            i,
                            tab["title"].as_str().unwrap_or_default(),
                        );
                    }
                });
                ui.data_mut(|d| d.insert_temp(id, selected));
                if let Some(child) = children.get(selected) {
                    self.draw(ui, child);
                }
            }
            "Modal" => {
                let mut open = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or_default();
                if let Some(trigger) = children.first().filter(|n| n.kind != "Missing") {
                    let r = if trigger.kind == "Button" {
                        self.button(ui, trigger, true)
                    } else {
                        self.clickable(ui, trigger, Frame::NONE)
                    };
                    accessible(&r, trigger);
                    open |= r.clicked();
                }
                if open {
                    let response = egui::Modal::new(id.with("dialog")).show(ui.ctx(), |ui| {
                        if let Some(content) = children.get(1) {
                            self.draw(ui, content);
                        }
                        if ui.button("Close").clicked() {
                            ui.close();
                        }
                    });
                    open = !response.should_close();
                }
                ui.data_mut(|d| d.insert_temp(id, open));
            }
            "CheckBox" | "TextField" | "ChoicePicker" | "Slider" | "DateTimeInput" => {
                return ui
                    .add_enabled_ui(node.enabled, |ui| self.input(ui, node, id))
                    .inner;
            }
            "Icon" | "Image" | "Video" | "AudioPlayer" => return media::show(ui, node, id),
            _ => {}
        }
        None
    }

    fn button(&mut self, ui: &mut Ui, node: &Node, enabled: bool) -> Response {
        ui.add_enabled_ui(enabled, |ui| {
            let primary = string(node, "variant") == "primary";
            let fill = ui.visuals().selection.bg_fill;
            if primary {
                let foreground = if fill.intensity() > 0.55 {
                    Color32::BLACK
                } else {
                    Color32::WHITE
                };
                ui.visuals_mut().override_text_color = Some(foreground);
                ui.visuals_mut().code_bg_color = fill.lerp_to_gamma(foreground, 0.12);
            }
            if let Some(child) = node.children.first() {
                if child.kind == "Text" {
                    text_widget(ui, child, |ui, label| {
                        let mut button =
                            egui::Button::new(label).frame(string(node, "variant") != "borderless");
                        if primary {
                            button = button.fill(fill);
                        }
                        ui.add(button)
                    })
                } else {
                    let frame = match string(node, "variant") {
                        "primary" => Frame::group(ui.style()).fill(fill),
                        "borderless" => Frame::NONE,
                        _ => Frame::group(ui.style())
                            .fill(ui.visuals().widgets.inactive.weak_bg_fill),
                    };
                    self.clickable(ui, child, frame)
                }
            } else {
                ui.button("")
            }
        })
        .inner
    }

    fn clickable(&mut self, ui: &mut Ui, child: &Node, frame: Frame) -> Response {
        let r = ui
            .scope_builder(UiBuilder::new().sense(egui::Sense::click()), |ui| {
                frame.show(ui, |ui| {
                    let opacity = ui.painter().opacity();
                    ui.disable();
                    ui.set_opacity(opacity);
                    self.draw(ui, child);
                });
            })
            .response;
        r.widget_info(|| {
            egui::WidgetInfo::labeled(egui::Role::Button, r.enabled(), string(child, "label"))
        });
        r
    }
}

fn text_widget(
    ui: &mut Ui,
    node: &Node,
    widget: impl FnOnce(&mut Ui, egui::WidgetText) -> Response,
) -> Response {
    let scale = match string(node, "variant") {
        "h1" => 2.5,
        "h2" => 2.0,
        "h3" => 1.75,
        "h4" => 1.5,
        "h5" => 1.25,
        "caption" => 0.8,
        _ => 1.0,
    };
    let size = egui::TextStyle::Body.resolve(ui.style()).size * scale;
    let runs = omochi_renderer_core::component_text_runs(&node.props);
    let bold = runs.iter().any(|r| r.style.bold).then(|| {
        runs.iter()
            .flat_map(|r| r.text.chars().map(|_| r.style.bold))
            .collect::<Vec<_>>()
    });
    let label = egui::WidgetText::concat(
        ui,
        runs.into_iter().map(|run| {
            let mut text = RichText::new(run.text).size(size);
            if scale > 1.0 || run.style.bold {
                text = text.strong();
                if let Some(color) = ui.visuals().override_text_color {
                    text = text.color(color);
                }
            }
            if scale < 1.0 || run.style.italic {
                text = text.italics();
            }
            if run.style.strike {
                text = text.strikethrough();
            }
            if run.style.code {
                text = text.code();
            }
            text
        }),
    );
    let Some(bold) = bold else {
        return widget(ui, label);
    };
    let layer = ui.layer_id();
    let first = ui
        .ctx()
        .graphics(|g| g.get(layer).map_or(0, |l| l.next_idx().0));
    let response = widget(ui, label);
    // egui's default fonts are static. Paint a second copy of the emphasized
    // glyphs, using the native widget's exact wrapping, colors and clipping.
    let pixel = ui.ctx().pixels_per_point().recip();
    ui.ctx().graphics_mut(|g| {
        let list = g.entry(layer);
        let overlay = list.all_entries().skip(first).find_map(|entry| {
            let egui::Shape::Text(text) = &entry.shape else {
                return None;
            };
            let mut overlay = text.clone();
            overlay.pos.x += pixel;
            let galley = std::sync::Arc::make_mut(&mut overlay.galley);
            let mut styles = bold.iter().copied();
            galley.num_indices = 0;
            for placed in &mut galley.rows {
                let row = std::sync::Arc::make_mut(&mut placed.row);
                let mesh = &mut row.visuals.mesh;
                let mut keep = vec![false; mesh.vertices.len()];
                for glyph in &row.glyphs {
                    if styles.next() == Some(true) && !glyph.uv_rect.is_nothing() {
                        let start = glyph.first_vertex as usize;
                        keep[start..start + 4].fill(true);
                    }
                }
                if placed.ends_with_newline {
                    styles.next();
                }
                mesh.indices.retain(|&i| keep[i as usize]);
                galley.num_indices += mesh.indices.len();
            }
            Some((entry.clip_rect, egui::Shape::Text(overlay)))
        });
        if let Some((clip, shape)) = overlay {
            list.add(clip, shape);
        }
    });
    response
}
