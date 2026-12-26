use super::{Surface, controls, media};
use gpui::{prelude::*, *};
use gpui_component::{
    Disableable, WindowExt,
    button::{Button, ButtonCustomVariant, ButtonVariants},
    tooltip::Tooltip,
};
use omochi_renderer_core::Node;
use serde_json::Value;

pub(super) fn string<'a>(props: &'a Value, key: &str) -> &'a str {
    props[key].as_str().unwrap_or_default()
}

#[derive(IntoElement)]
pub(super) struct Mounted(pub Surface);
impl RenderOnce for Mounted {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        // Existing text/button-only hosts do not need a new bootstrap step.
        if !cx.has_global::<gpui_component::Theme>() {
            gpui_component::init(cx);
        }
        let surface = &self.0;
        let mut body = div().w_full().min_h_0().flex().flex_col();
        let theme = surface.panel.theme(&surface.id);
        let color =
            u32::from_str_radix(string(&theme, "primaryColor").trim_start_matches('#'), 16).ok();
        if let Some(node) = surface.panel.tree(&surface.id) {
            let icon = string(&theme, "iconUrl");
            let name = string(&theme, "agentDisplayName");
            if !name.is_empty() || !icon.is_empty() {
                let mut attribution = div().flex().items_center().gap_2();
                if !icon.is_empty() {
                    attribution = attribution
                        .child(media::picture(icon, "icon", "contain", name, window, cx));
                }
                body = body.child(attribution.child(name.to_owned()));
            }
            body = body.child(render_node(&node, surface, color, window, cx));
        }
        body
    }
}

fn render_node(
    n: &Node,
    s: &Surface,
    color: Option<u32>,
    w: &mut Window,
    cx: &mut App,
) -> AnyElement {
    w.with_id(SharedString::from(n.key.clone()), |w| {
        let p = &n.props;
        let variant = string(p, "variant");
        let content = match n.kind.as_str() {
            "Text" => {
                let (size, bold) = match variant {
                    "h1" => (32., true),
                    "h2" => (28., true),
                    "h3" => (24., true),
                    "h4" => (20., true),
                    "h5" => (18., true),
                    "caption" => (12., false),
                    _ => (16., false),
                };
                div()
                    .text_size(px(size))
                    .when(bold, |d| d.font_weight(FontWeight::BOLD))
                    .child(super::text::formatted(p))
                    .into_any_element()
            }
            "Row" | "Column" | "List" => {
                let horizontal = n.kind == "Row" || string(p, "direction") == "horizontal";
                let mut layout = div().id("layout").flex().min_w_0().min_h_0().w_full();
                layout = if horizontal {
                    layout.flex_row()
                } else {
                    layout.flex_col()
                };
                layout.style().align_items = Some(match string(p, "align") {
                    "start" => AlignItems::Start,
                    "end" => AlignItems::End,
                    "center" => AlignItems::Center,
                    _ => AlignItems::Stretch,
                });
                layout.style().justify_content = Some(match string(p, "justify") {
                    "end" => AlignContent::End,
                    "center" => AlignContent::Center,
                    "spaceBetween" => AlignContent::SpaceBetween,
                    "spaceAround" => AlignContent::SpaceAround,
                    "spaceEvenly" => AlignContent::SpaceEvenly,
                    "stretch" => AlignContent::Stretch,
                    _ => AlignContent::Start,
                });
                if n.kind == "List" {
                    layout = if horizontal {
                        layout.overflow_x_scroll()
                    } else {
                        layout.max_h(relative(1.)).overflow_y_scroll()
                    };
                }
                for (index, child) in n.children.iter().enumerate() {
                    let mut slot = div().flex().flex_col().min_w_0().min_h_0();
                    if n.kind == "List" {
                        slot = slot.flex_shrink_0();
                    }
                    if let Some(weight) = child.props["weight"].as_f64().filter(|v| *v > 0.) {
                        slot = slot.flex_basis(px(0.));
                        slot.style().flex_grow = Some(weight as f32);
                    } else if string(p, "justify") == "stretch" {
                        slot = slot.flex_1();
                    }
                    if let Some(marker) = n.list_marker(index) {
                        slot = slot.flex_row().gap_2().child(marker);
                    }
                    layout = layout.child(slot.child(render_node(child, s, color, w, cx)));
                }
                layout.into_any_element()
            }
            "Card" => div()
                .border_1()
                .border_color(rgb(0xcbd0d7))
                .rounded_lg()
                .p_3()
                .children(n.children.first().map(|v| render_node(v, s, color, w, cx)))
                .into_any_element(),
            "Divider" => if string(p, "axis") == "vertical" {
                div().w_px().min_h(px(16.)).h_full()
            } else {
                div().h_px().w_full()
            }
            .bg(rgb(0xcbd0d7))
            .into_any_element(),
            "Tabs" => {
                let active = w.use_keyed_state("active", cx, |_, _| 0usize);
                let ix = (*active.read(cx)).min(n.children.len().saturating_sub(1));
                let mut bar = div().flex().flex_wrap();
                if let Some(tabs) = p["tabs"].as_array() {
                    for (i, t) in tabs.iter().enumerate() {
                        let a = active.clone();
                        bar = bar.child(
                            Button::new(i)
                                .label(string(t, "title").to_owned())
                                .when(i == ix, |b| primary(b, color, cx))
                                .on_click(move |_, _, cx| {
                                    a.update(cx, |v, cx| {
                                        *v = i;
                                        cx.notify();
                                    })
                                }),
                        );
                    }
                }
                div()
                    .flex()
                    .flex_col()
                    .child(bar)
                    .children(n.children.get(ix).map(|v| render_node(v, s, color, w, cx)))
                    .into_any_element()
            }
            "Modal" => {
                let mut button = Button::new("open").tab_stop(true);
                if let Some(trigger) = n.children.first() {
                    // A Button used as a trigger supplies its appearance; the modal owns activation.
                    let label = if trigger.kind == "Button" {
                        trigger.children.first()
                    } else {
                        Some(trigger)
                    };
                    if let Some(label) = label {
                        button = button.child(render_node(label, s, color, w, cx));
                    }
                }
                let surf = s.clone();
                let key = n.key.clone();
                button
                    .on_click(move |_, w, cx| {
                        let surf = surf.clone();
                        let key = key.clone();
                        w.open_dialog(cx, move |dialog, w, cx| {
                            let root = surf.panel.tree(&surf.id);
                            let content = root
                                .as_ref()
                                .and_then(|v| find_node(v, &key))
                                .and_then(|v| v.children.get(1));
                            dialog.children(content.map(|v| render_node(v, &surf, color, w, cx)))
                        });
                    })
                    .into_any_element()
            }
            "Button" => {
                let mut b = Button::new("button").tab_stop(true).disabled(!n.enabled);
                b = match variant {
                    "primary" => primary(b, color, cx),
                    "borderless" => b.ghost(),
                    _ => b,
                };
                if let Some(child) = n.children.first() {
                    b = b.child(render_node(child, s, color, w, cx));
                }
                let key = n.key.clone();
                let id = n.id.clone();
                let surf = s.clone();
                b.on_click(move |_, w, cx| surf.activate(&key, &id, w, cx))
                    .into_any_element()
            }
            "TextField" | "CheckBox" | "ChoicePicker" | "Slider" | "DateTimeInput" => {
                controls::control(n, s, w, cx)
            }
            "Image" => media::picture(
                string(p, "url"),
                variant,
                string(p, "fit"),
                string(p, "description"),
                w,
                cx,
            ),
            "Icon" => media::Icon(p["name"].clone()).into_any_element(),
            "Video" | "AudioPlayer" => media::playback(n, w, cx),
            _ => div().into_any_element(),
        };
        let mut result = div()
            .id(SharedString::from(n.key.clone()))
            .flex()
            .flex_col()
            .min_w_0()
            .min_h_0()
            .child(content);
        if !matches!(n.kind.as_str(), "Row" | "Column" | "List" | "Missing") {
            result = result.m_2();
        }
        let accessibility = &p["accessibility"];
        let hint = ["label", "description"]
            .iter()
            .filter_map(|k| accessibility[k].as_str())
            .collect::<Vec<_>>()
            .join("\n");
        if !hint.is_empty() {
            result = result.tooltip(move |w, cx| Tooltip::new(hint.clone()).build(w, cx));
        }
        for notice in &n.notices {
            result = result.child(div().text_sm().child(notice.message.clone()));
        }
        for error in &n.errors {
            result = result.child(
                div()
                    .text_sm()
                    .text_color(rgb(0xb22c30))
                    .child(error.clone()),
            );
        }
        result.into_any_element()
    })
}

fn primary(button: Button, color: Option<u32>, cx: &App) -> Button {
    match color {
        Some(c) => {
            let background: Hsla = rgb(c).into();
            let channel = |shift: u32| {
                let channel = ((c >> shift) & 255) as f32 / 255.;
                if channel <= 0.04045 {
                    channel / 12.92
                } else {
                    ((channel + 0.055) / 1.055).powf(2.4)
                }
            };
            let luminance = 0.2126 * channel(16) + 0.7152 * channel(8) + 0.0722 * channel(0);
            let foreground = if luminance > 0.179 {
                rgb(0)
            } else {
                rgb(0xffffff)
            };
            button.custom(
                ButtonCustomVariant::new(cx)
                    .color(background)
                    .foreground(foreground.into())
                    .hover(background)
                    .active(background),
            )
        }
        None => button.primary(),
    }
}

fn find_node<'a>(n: &'a Node, key: &str) -> Option<&'a Node> {
    if n.key == key {
        Some(n)
    } else {
        n.children.iter().find_map(|v| find_node(v, key))
    }
}
