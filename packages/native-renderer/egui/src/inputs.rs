use super::{View, accessible, string};
use chrono::{Datelike, Local, NaiveDate, NaiveTime, Timelike};
use egui::{Id, Response, Ui};
use omochi_renderer_core::{Node, parse_input_datetime, slider_position, slider_value};
use serde_json::{Value, json};

impl View<'_> {
    pub(super) fn input(&mut self, ui: &mut Ui, node: &Node, id: Id) -> Option<Response> {
        let label = string(node, "label");
        let value = &node.props["value"];
        let mut next = None;
        let r = match node.kind.as_str() {
            "CheckBox" => {
                let mut checked = value.as_bool().unwrap_or_default();
                let r = ui.checkbox(&mut checked, label);
                if r.changed() {
                    next = Some(json!(checked));
                }
                r
            }
            "Slider" => {
                let min = node.props["min"].as_f64().unwrap_or(0.);
                let max = node.props["max"].as_f64().unwrap_or(100.);
                let mut number = value.as_f64().unwrap_or(min);
                // egui computes its rail and ticks from max - min. Switch to
                // positions when that difference cannot be represented.
                let wide = max > min && !(max - min).is_finite();
                let mut slider = if wide {
                    number = slider_position(min, max, number);
                    egui::Slider::new(&mut number, 0.0..=1.)
                        .custom_formatter(move |t, _| format!("{:e}", slider_value(min, max, t)))
                        .custom_parser(move |text| {
                            let value = text.parse::<f64>().ok()?;
                            value.is_finite().then(|| slider_position(min, max, value))
                        })
                } else {
                    egui::Slider::new(&mut number, min..=max)
                }
                .text(label);
                if let Some(steps) = node.props["steps"].as_f64() {
                    // The model may supply a value between ticks. Only a
                    // user edit should snap it to the current grid.
                    slider = slider
                        .clamping(egui::SliderClamping::Edits)
                        .step_by(if wide {
                            1. / steps
                        } else {
                            (max - min) / steps
                        });
                }
                let r = ui.add(slider);
                if r.changed() {
                    if wide {
                        number = slider_value(min, max, number);
                    } else if max >= min {
                        // Rounding to a step can put the last tick just outside the range.
                        number = number.clamp(min, max);
                    }
                    next = Some(json!(number));
                }
                r
            }
            "TextField" => {
                if !label.is_empty() {
                    ui.label(label);
                }
                let mut s = value.as_str().unwrap_or_default().to_owned();
                let variant = string(node, "variant");
                let widget = if variant == "longText" {
                    egui::TextEdit::multiline(&mut s)
                } else {
                    egui::TextEdit::singleline(&mut s).password(variant == "obscured")
                };
                let r = ui.add(
                    widget
                        .id(id.with("input"))
                        .hint_text(string(node, "placeholder"))
                        .desired_width(ui.available_width().min(320.)),
                );
                if r.changed()
                    && (variant != "number"
                        || s.is_empty()
                        || ["-", "+", ".", "-."].contains(&s.as_str())
                        || s.parse::<f64>().is_ok_and(f64::is_finite))
                {
                    next = Some(json!(s));
                }
                r
            }
            "ChoicePicker" => {
                if !label.is_empty() {
                    ui.label(label);
                }
                let mut filter = String::new();
                if node.props["filterable"].as_bool() == Some(true) {
                    filter = ui.data(|d| d.get_temp::<String>(id)).unwrap_or_default();
                    let r = ui.add(
                        egui::TextEdit::singleline(&mut filter)
                            .hint_text("Filter")
                            .desired_width(ui.available_width().min(220.)),
                    );
                    r.ctx
                        .accesskit_node_builder(r.id, |a| a.set_label(format!("Filter {label}")));
                    if r.changed() {
                        ui.data_mut(|d| d.insert_temp(id, filter.clone()));
                    }
                }
                let filter = filter.to_lowercase();
                let multi = string(node, "variant") == "multipleSelection";
                let chips = string(node, "displayStyle") == "chips";
                let mut list = value.as_array().cloned().unwrap_or_default();
                let render = |ui: &mut Ui| {
                    for option in node.props["options"].as_array().into_iter().flatten() {
                        let name = option["label"].as_str().unwrap_or_default();
                        if !name.to_lowercase().contains(&filter) {
                            continue;
                        }
                        let v = &option["value"];
                        let selected = list.contains(v);
                        let changed = if chips {
                            ui.selectable_label(selected, name).clicked()
                        } else if multi {
                            ui.checkbox(&mut selected.clone(), name).clicked()
                        } else {
                            ui.radio(selected, name).clicked()
                        };
                        if changed {
                            if !multi {
                                list.clear();
                            }
                            if !selected || !multi {
                                list.push(v.clone());
                            } else {
                                list.retain(|item| item != v);
                            }
                            next = Some(Value::Array(list.clone()));
                        }
                    }
                };
                if chips {
                    ui.horizontal_wrapped(render).response
                } else {
                    ui.vertical(render).response
                }
            }
            "DateTimeInput" => {
                if !label.is_empty() {
                    ui.label(label);
                }
                let response = ui.horizontal_wrapped(|ui| date_time(ui, node, &mut next));
                response.response
            }
            _ => return None,
        };
        accessible(&r, node);
        if let Some(next) = next
            && let Err(error) = self.panel.edit_instance(self.surface, &node.key, next)
        {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        Some(r)
    }
}

fn date_time(ui: &mut Ui, node: &Node, next: &mut Option<Value>) {
    let date = node.props["enableDate"].as_bool().unwrap_or(false);
    let time = node.props["enableTime"].as_bool().unwrap_or(false);
    if !date && !time {
        return;
    }
    let current = string(node, "value");
    let now = Local::now().naive_local();
    let (date_part, time_part) =
        current
            .split_once('T')
            .unwrap_or(if date { (current, "") } else { ("", current) });
    let day = NaiveDate::parse_from_str(date_part, "%Y-%m-%d").unwrap_or(now.date());
    let zone_start = time_part
        .char_indices()
        .find(|(_, c)| matches!(c, 'Z' | '+' | '-'))
        .map_or(time_part.len(), |(i, _)| i);
    let (clock, zone) = time_part.split_at(zone_start);
    let t = NaiveTime::parse_from_str(clock, "%H:%M:%S%.f")
        .or_else(|_| NaiveTime::parse_from_str(clock, "%H:%M"))
        .unwrap_or_default();
    let mut y = day.year();
    let mut m = day.month();
    let mut d = day.day();
    let mut h = t.hour();
    let mut min = t.minute();
    let mut s = t.second();
    let mut changed = false;
    macro_rules! field {
        ($number:expr,$range:expr,$name:literal) => {{
            let r = ui.add(egui::DragValue::new($number).range($range).speed(0.2));
            r.ctx.accesskit_node_builder(r.id, |a| {
                a.set_label(format!("{} {}", string(node, "label"), $name))
            });
            changed |= r.on_hover_text($name).changed();
        }};
    }
    if date {
        field!(&mut y, 1..=9999, "Year");
        ui.label("–");
        field!(&mut m, 1..=12, "Month");
        ui.label("–");
        let last = (28..=31)
            .rev()
            .find(|&n| NaiveDate::from_ymd_opt(y, m, n).is_some())
            .unwrap_or(28);
        d = d.min(last);
        field!(&mut d, 1..=last, "Day");
    }
    if time {
        field!(&mut h, 0..=23, "Hour");
        ui.label(":");
        field!(&mut min, 0..=59, "Minute");
        ui.label(":");
        field!(&mut s, 0..=59, "Second");
    }
    if current.is_empty() {
        changed |= ui.button("Set").clicked();
    } else if ui.button("Clear").clicked() {
        *next = Some(json!(""));
        return;
    }
    if changed {
        let day = format!("{y:04}-{m:02}-{d:02}");
        let time_str = format!("{h:02}:{min:02}:{s:02}{zone}");
        let mut result = match (date, time) {
            (true, true) => format!("{day}T{time_str}"),
            (true, false) => day,
            _ => time_str,
        };
        for (bound, min) in [("min", true), ("max", false)] {
            let limit = string(node, bound);
            if let (Some(a), Some(b)) = (parse_input_datetime(&result), parse_input_datetime(limit))
                && ((min && a < b) || (!min && a > b))
            {
                result = limit.to_owned();
            }
        }
        *next = Some(json!(result));
    }
}
