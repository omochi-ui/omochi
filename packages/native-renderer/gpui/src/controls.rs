use super::{Surface, tree::string};
use chrono::{NaiveDate, NaiveTime};
use gpui::{prelude::*, *};
use gpui_component::{
    Disableable,
    button::{Button, ButtonVariants},
    calendar::{Date, Matcher},
    checkbox::Checkbox,
    date_picker::{DatePicker, DatePickerEvent, DatePickerState},
    input::{Input, InputEvent, InputState, NumberInput, NumberInputEvent, StepAction},
    slider::{Slider, SliderEvent, SliderState},
};
use omochi_renderer_core::{Node, slider_position, slider_value};
use serde_json::json;
use std::rc::Rc;

type Change = Rc<dyn Fn(String, &mut Window, &mut App)>;
struct Field {
    input: Entity<InputState>,
    placeholder: String,
    last_value: String,
    last_model: Option<String>,
    change: Change,
    _subscriptions: Vec<Subscription>,
}

// Keep a single digit as a draft until the second digit, Enter, or blur.
// Clear the cached model on commit so even a clamp to its old value repaints.
fn commit_clock_draft(
    text: &str,
    changed: bool,
    finished: bool,
    last_model: &mut Option<String>,
) -> bool {
    let commit = (changed && text.len() == 2) || (finished && last_model.as_deref() != Some(text));
    if commit {
        *last_model = None;
    }
    commit
}

/// Keep the platform editor and its selection across model updates and route
/// events through the callback from the most recent rendering of this node.
fn editor(
    variant: &str,
    value: Option<&str>,
    placeholder: &str,
    change: Change,
    w: &mut Window,
    cx: &mut App,
) -> Entity<InputState> {
    let clock = variant == "clock";
    let number = clock || variant == "number";
    let state = w.use_keyed_state(
        SharedString::from(format!("editor/{variant}")),
        cx,
        |w, cx| {
            let input = cx.new(|cx| {
                let mut field = InputState::new(w, cx)
                    .placeholder(placeholder.to_owned())
                    .masked(variant == "obscured")
                    .multi_line(variant == "longText")
                    .default_value(value.unwrap_or("").to_owned());
                if clock {
                    field = field.validate(|text, _| {
                        text.len() <= 2 && text.bytes().all(|b| b.is_ascii_digit())
                    });
                } else if number {
                    field = field.validate(|text, _| {
                        text.is_empty()
                            || matches!(text, "-" | "+" | "." | "-.")
                            || text.parse::<f64>().is_ok()
                    });
                }
                field
            });
            let typing = cx.subscribe_in(
                &input,
                w,
                move |field: &mut Field, input, event: &InputEvent, w, cx| {
                    let next = input.read(cx).value().to_string();
                    let changed = matches!(event, InputEvent::Change) && next != field.last_value;
                    if changed {
                        field.last_value = next.clone();
                    }
                    if clock {
                        let finish =
                            matches!(event, InputEvent::Blur | InputEvent::PressEnter { .. });
                        if !commit_clock_draft(&next, changed, finish, &mut field.last_model) {
                            return;
                        }
                    } else if !changed {
                        return;
                    }
                    (field.change)(next, w, cx);
                    cx.notify();
                },
            );
            let mut subs = vec![typing];
            if number {
                subs.push(cx.subscribe_in(
                    &input,
                    w,
                    move |_, input, event: &NumberInputEvent, w, cx| {
                        let NumberInputEvent::Step(step) = event;
                        let value = input.read(cx).value().parse::<f64>().unwrap_or(0.)
                            + if *step == StepAction::Increment {
                                1.
                            } else {
                                -1.
                            };
                        let value = if clock {
                            format!("{:02}", (value as i32).clamp(0, 99))
                        } else {
                            value.to_string()
                        };
                        input.update(cx, |input, cx| input.set_value(value, w, cx));
                    },
                ));
            }
            Field {
                input,
                placeholder: placeholder.to_owned(),
                last_model: value.map(str::to_owned),
                last_value: value.unwrap_or("").into(),
                change: change.clone(),
                _subscriptions: subs,
            }
        },
    );
    state.update(cx, |field, cx| {
        field.change = change;
        if field.placeholder != placeholder {
            field.placeholder = placeholder.to_owned();
            field.input.update(cx, |input, cx| {
                input.set_placeholder(placeholder.to_owned(), w, cx)
            });
        }
        if let Some(text) = value
            && field.last_model.as_deref() != Some(text)
        {
            field.last_model = Some(text.to_owned());
            if field.last_value == text {
                return field.input.clone();
            }
            field.last_value = text.to_owned();
            field
                .input
                .update(cx, |input, cx| input.set_value(text.to_owned(), w, cx));
        }
        field.input.clone()
    })
}

pub(super) fn control(n: &Node, s: &Surface, w: &mut Window, cx: &mut App) -> AnyElement {
    let p = &n.props;
    let variant = string(p, "variant");
    let label = string(p, "label").to_owned();
    let surf = s.clone();
    let key = n.key.clone();
    let edit = move |value, w: &mut Window, cx: &mut App| surf.edit(&key, value, w, cx);
    if n.kind == "CheckBox" {
        return Checkbox::new("check")
            .disabled(!n.enabled)
            .tab_stop(true)
            .label(label)
            .checked(p["value"].as_bool().unwrap_or(false))
            .on_click(move |checked, w, cx| edit(json!(checked), w, cx))
            .into_any_element();
    }
    let mut group = div().flex().flex_col().gap_1().min_w(px(80.));
    if !label.is_empty() {
        group = group.child(label);
    }
    match n.kind.as_str() {
        "TextField" => {
            let input = editor(
                variant,
                Some(string(p, "value")),
                string(p, "placeholder"),
                Rc::new(move |text, w, cx| edit(json!(text), w, cx)),
                w,
                cx,
            );
            if variant == "number" {
                group = group.child(NumberInput::new(&input).disabled(!n.enabled));
            } else {
                group = group.child(
                    Input::new(&input)
                        .disabled(!n.enabled)
                        .when(variant == "longText", |v| v.h(px(88.))),
                );
            }
        }
        "Slider" => {
            let min = p["min"].as_f64().unwrap_or(0.);
            let max = p["max"].as_f64().unwrap_or(100.);
            let val = p["value"].as_f64().unwrap_or(min);
            let steps = p["steps"].as_f64();
            if max > min {
                // GPUI rounds from zero. Use a unit interval so the first
                // division always corresponds to the declared minimum.
                let divisions = steps
                    .unwrap_or(1000.)
                    .min(f64::from(1 << f32::MANTISSA_DIGITS));
                let fraction = slider_position(min, max, val);
                let position = fraction as f32;
                let state = w.use_keyed_state(
                    SharedString::from(format!("slider/{min}/{max}/{divisions}")),
                    cx,
                    |_, _| {
                        SliderState::new()
                            .min(0.)
                            .max(1.)
                            .step((1. / divisions) as f32)
                            .default_value(position)
                    },
                );
                if state.read(cx).value().start() != position {
                    state.update(cx, |slider, cx| slider.set_value(position, w, cx));
                }
                // The control retains focus across edits to ".", while the
                // subscription must follow the current interaction key.
                w.use_keyed_state(
                    SharedString::from(format!("listen/{min}/{max}/{divisions}/{}", n.key)),
                    cx,
                    |w, cx| {
                        cx.subscribe_in(&state, w, move |_, _, event, w, cx| {
                            let SliderEvent::Change(value) = event;
                            edit(json!(slider_value(min, max, value.start().into())), w, cx);
                        })
                    },
                );
                let slider = Slider::new(&state).disabled(!n.enabled);
                if n.enabled {
                    let focus = w
                        .use_keyed_state("slider-focus", cx, |_, cx| {
                            cx.focus_handle().tab_stop(true)
                        })
                        .read(cx)
                        .clone();
                    let surf = s.clone();
                    let key = n.key.clone();
                    group = group.child(
                        div()
                            .id("adjust")
                            .track_focus(&focus)
                            .focus(|style| style.border_1().border_color(rgb(0x52749b)))
                            .on_key_down(move |event, w, cx| {
                                let step = 1. / steps.unwrap_or(100.);
                                let next = match event.keystroke.key.as_str() {
                                    "left" | "down" => fraction - step,
                                    "right" | "up" => fraction + step,
                                    "home" => 0.,
                                    "end" => 1.,
                                    _ => return,
                                };
                                surf.edit(&key, json!(slider_value(min, max, next)), w, cx);
                                cx.stop_propagation();
                            })
                            .child(slider),
                    );
                } else {
                    group = group.child(slider);
                }
            }
        }
        "ChoicePicker" => {
            let filter = if p["filterable"].as_bool() == Some(true) {
                let input = editor(
                    "filter",
                    None,
                    "Filter choices",
                    Rc::new(|_, _, _| {}),
                    w,
                    cx,
                );
                group = group.child(Input::new(&input));
                input.read(cx).value().to_lowercase()
            } else {
                String::new()
            };
            let chips = string(p, "displayStyle") == "chips";
            let multiple = variant == "multipleSelection";
            let value = p["value"].as_array().cloned().unwrap_or_default();
            let mut choices = if chips {
                div().flex().flex_wrap().gap_1()
            } else {
                div().flex().flex_col()
            };
            for (i, option) in p["options"].as_array().into_iter().flatten().enumerate() {
                let title = string(option, "label");
                if !title.to_lowercase().contains(&filter) {
                    continue;
                }
                let option = option["value"].clone();
                let checked = value.contains(&option);
                let mut next = if multiple { value.clone() } else { Vec::new() };
                if checked && multiple {
                    next.retain(|v| v != &option);
                } else if !next.contains(&option) {
                    next.push(option);
                }
                let surf = s.clone();
                let key = n.key.clone();
                let select =
                    move |w: &mut Window, cx: &mut App| surf.edit(&key, json!(next), w, cx);
                choices = if chips {
                    choices.child(
                        Button::new(i)
                            .disabled(!n.enabled)
                            .label(title.to_owned())
                            .tab_stop(true)
                            .when(checked, |b| b.primary())
                            .on_click(move |_, w, cx| select(w, cx)),
                    )
                } else {
                    choices.child(
                        Checkbox::new(i)
                            .disabled(!n.enabled)
                            .label(title.to_owned())
                            .tab_stop(true)
                            .checked(checked)
                            .on_click(move |_, w, cx| select(w, cx)),
                    )
                };
            }
            group = group.child(choices);
        }
        "DateTimeInput" => group = group.child(datetime(n, s, w, cx)),
        _ => {}
    }
    group.into_any_element()
}

fn date_part(text: &str) -> Option<NaiveDate> {
    text.get(..10)
        .and_then(|v| NaiveDate::parse_from_str(v, "%Y-%m-%d").ok())
}

// Floating datetimes and date-only bounds use UTC for comparisons in the core.
fn editor_offset(time: &str) -> chrono::FixedOffset {
    omochi_renderer_core::parse_zoned_datetime(&format!("2000-01-01T{time}"))
        .map(|dt| *dt.offset())
        .unwrap_or_else(|| chrono::FixedOffset::east_opt(0).unwrap())
}

fn calendar_bound(value: &str, time: &str) -> Option<chrono::DateTime<chrono::FixedOffset>> {
    Some(
        omochi_renderer_core::parse_input_datetime(value)?
            .and_utc()
            .with_timezone(&editor_offset(time)),
    )
}

fn calendar_bound_day(
    bound: &str,
    time: &str,
    with_time: bool,
    minimum: bool,
) -> Option<NaiveDate> {
    let limit = calendar_bound(bound, if with_time { time } else { "" })?;
    let day = limit.date_naive();
    // A date-only selection commits midnight UTC, so a lower bound later
    // that day makes the entire day unavailable.
    if !with_time && minimum && limit.time() != NaiveTime::MIN {
        day.succ_opt()
    } else {
        Some(day)
    }
}

fn bounded_time(day: Option<NaiveDate>, time: &str, min: &str, max: &str) -> String {
    let time = if time.is_empty() { "00:00" } else { time };
    let value = day.map_or_else(|| time.to_owned(), |d| format!("{d}T{time}"));
    let Some(selected) = omochi_renderer_core::parse_input_datetime(&value) else {
        return value;
    };
    for (bound, lower) in [(min, true), (max, false)] {
        if let Some(limit) = calendar_bound(bound, time)
            && ((lower && selected < limit.naive_utc()) || (!lower && selected > limit.naive_utc()))
        {
            if day.is_some() {
                return limit.to_rfc3339_opts(chrono::SecondsFormat::AutoSi, true);
            }
            if !bound.contains('T') && bound.contains(':') {
                return bound.to_owned();
            }
            // A time-only wire value is always anchored on the epoch's local
            // date. Choose an offset which keeps that date when removing it.
            let epoch = chrono::DateTime::UNIX_EPOCH.date_naive();
            let original = omochi_renderer_core::parse_zoned_datetime(bound);
            let edge = if limit.date_naive() < epoch {
                23 * 60 + 59
            } else {
                -(23 * 60 + 59)
            };
            for zone in [
                Some(*limit.offset()),
                original.map(|v| *v.offset()),
                chrono::FixedOffset::east_opt(edge * 60),
            ]
            .into_iter()
            .flatten()
            {
                let local = limit.with_timezone(&zone);
                if local.date_naive() == epoch {
                    return local
                        .to_rfc3339_opts(chrono::SecondsFormat::AutoSi, true)
                        .split_once('T')
                        .unwrap()
                        .1
                        .to_owned();
                }
            }
            // No time on the protocol's anchor date can satisfy this bound.
            return value;
        }
    }
    value
}

fn datetime(n: &Node, s: &Surface, w: &mut Window, cx: &mut App) -> impl IntoElement + use<> {
    let p = &n.props;
    let date = p["enableDate"].as_bool().unwrap_or(false);
    let time = p["enableTime"].as_bool().unwrap_or(false);
    let text = string(p, "value");
    let current_date = date_part(text);
    let current_time = if date {
        text.split_once('T').map(|v| v.1).unwrap_or("")
    } else {
        text
    };
    let mut group = div().flex().flex_wrap().gap_2();
    if date {
        let min = calendar_bound_day(string(p, "min"), current_time, time, true);
        let max = calendar_bound_day(string(p, "max"), current_time, time, false);
        let selected = w.use_keyed_state(
            SharedString::from(format!("date/{min:?}/{max:?}")),
            cx,
            |w, cx| {
                DatePickerState::new(w, cx)
                    .date_format("%Y-%m-%d")
                    .disabled_matcher(Matcher::interval(min, max))
            },
        );
        if selected.read(cx).date().start() != current_date {
            selected.update(cx, |picker, cx| {
                picker.set_date(Date::Single(current_date), w, cx)
            });
        }
        // The time suffix can change independently while the calendar stays mounted.
        let clock = w.use_keyed_state("time-suffix", cx, |_, _| {
            <(String, String, String)>::default()
        });
        clock.update(cx, |v, _| {
            *v = (
                current_time.to_owned(),
                string(p, "min").into(),
                string(p, "max").into(),
            )
        });
        let surf = s.clone();
        let key = n.key.clone();
        w.use_keyed_state(
            SharedString::from(format!("listen-date/{min:?}/{max:?}/{time}/{}", n.key)),
            cx,
            |w, cx| {
                cx.subscribe_in(&selected, w, move |_, _, event, w, cx| {
                    let DatePickerEvent::Change(d) = event;
                    let value = d
                        .start()
                        .map(|d| {
                            let t = clock.read(cx);
                            if time {
                                bounded_time(Some(d), &t.0, &t.1, &t.2)
                            } else {
                                d.to_string()
                            }
                        })
                        .unwrap_or_default();
                    surf.edit(&key, json!(value), w, cx);
                })
            },
        );
        group = group.child(
            DatePicker::new(&selected)
                .cleanable(true)
                .disabled(!n.enabled),
        );
    }
    if time {
        let surf = s.clone();
        let key = n.key.clone();
        // Accept ISO seconds/fractions and offsets from the model and preserve them
        // when changing only the hour or minute with the picker.
        let suffix = current_time.get(5..).unwrap_or("").to_owned();
        let hour = current_time
            .get(..2)
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        let minute = current_time
            .get(3..5)
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        for (part, value, limit) in [("Hour", hour, 23), ("Minute", minute, 59)] {
            let surf = surf.clone();
            let key = key.clone();
            let suffix = suffix.clone();
            let min = string(p, "min").to_owned();
            let max = string(p, "max").to_owned();
            let write = move |value: i32, w: &mut Window, cx: &mut App| {
                let (h, m) = if part == "Hour" {
                    (value, minute)
                } else {
                    (hour, value)
                };
                if NaiveTime::from_hms_opt(h as u32, m as u32, 0).is_none() {
                    return;
                }
                let time = format!("{h:02}:{m:02}{suffix}");
                if date && current_date.is_none() {
                    return;
                }
                let value = bounded_time(if date { current_date } else { None }, &time, &min, &max);
                surf.edit(&key, json!(value), w, cx);
            };
            group = group.child(w.with_id(part, |w| {
                let input = editor(
                    "clock",
                    Some(&format!("{value:02}")),
                    "",
                    Rc::new(move |v, w, cx| {
                        if let Ok(v) = v.parse::<i32>() {
                            write(v.clamp(0, limit), w, cx);
                        }
                    }),
                    w,
                    cx,
                );
                div().w(px(88.)).child(div().text_xs().child(part)).child(
                    NumberInput::new(&input)
                        .disabled(!n.enabled || (date && current_date.is_none())),
                )
            }));
        }
    }
    group
}

#[cfg(test)]
mod tests {
    use super::{bounded_time, calendar_bound, calendar_bound_day, commit_clock_draft};
    use chrono::NaiveDate;
    #[test]
    fn minute_precision_clock_preserves_offsets_during_bounded_edits() {
        let day = chrono::NaiveDate::from_ymd_opt(2026, 5, 1).unwrap();
        assert_eq!(
            bounded_time(Some(day), "12:31+02:00", "", "2026-05-01T10:30:00Z"),
            "2026-05-01T12:30:00+02:00"
        );
        assert_eq!(bounded_time(None, "12:31+02:00", "", "10:30Z"), "10:30Z");
    }

    #[test]
    fn clock_drafts_resync_when_the_committed_minute_is_unchanged() {
        let mut displayed_model = Some("30".to_owned());
        assert!(!commit_clock_draft("2", true, false, &mut displayed_model));
        assert!(commit_clock_draft("20", true, false, &mut displayed_model));
        assert_eq!(bounded_time(None, "09:20", "09:30", ""), "09:30");
        assert_ne!(displayed_model.as_deref(), Some("30"));
        assert!(commit_clock_draft(
            "4",
            false,
            true,
            &mut Some("30".to_owned())
        ));
    }

    #[test]
    fn either_clock_field_can_make_the_first_time_only_selection() {
        assert_eq!(
            bounded_time(None, "00:45", "", "1970-01-01T00:30:00+01:00"),
            "00:30:00+01:00"
        );
        for first in ["09:00", "00:30"] {
            assert_eq!(bounded_time(None, first, "09:30", "09:45"), "09:30");
        }
        assert_eq!(bounded_time(None, "09:42", "09:30", "09:45"), "09:42");
    }
    #[test]
    fn date_only_picker_enables_only_days_with_admissible_utc_midnights() {
        let may2 = NaiveDate::from_ymd_opt(2026, 5, 2).unwrap();
        for (bound, minimum) in [
            ("2026-05-01T12:00:00Z", true),
            ("2026-05-01T23:30:00-10:00", false),
            ("2026-05-02", true),
        ] {
            assert_eq!(calendar_bound_day(bound, "", false, minimum), Some(may2));
        }
    }
    #[test]
    fn calendar_and_selection_compare_bounds_in_the_editors_timezone() {
        let day = NaiveDate::from_ymd_opt(2026, 5, 2).unwrap();
        let min = "2026-05-01T23:30:00-10:00";
        assert_eq!(calendar_bound(min, "").unwrap().date_naive(), day);
        assert_eq!(bounded_time(Some(day), "", min, ""), "2026-05-02T09:30:00Z");
        assert_eq!(
            bounded_time(Some(day), "12:00", "", "2026-05-02"),
            "2026-05-02T00:00:00Z"
        );
        assert_eq!(
            bounded_time(Some(day), "00:00:00+02:00", min, ""),
            "2026-05-02T11:30:00+02:00"
        );
    }
    #[test]
    fn first_calendar_selection_uses_an_allowed_time() {
        let day = NaiveDate::from_ymd_opt(2026, 5, 1).unwrap();
        let min = "2026-05-01T09:00:00Z";
        let max = "2026-05-01T17:00:00Z";
        assert_eq!(bounded_time(Some(day), "", min, max), min);
        assert_eq!(bounded_time(Some(day), "21:00", min, max), max);
        assert_eq!(
            bounded_time(Some(day), "12:30", min, max),
            "2026-05-01T12:30"
        );
    }
}
