use super::{View, string};
use egui::{Align, Layout, Rect, Ui, UiBuilder, Vec2, pos2, vec2};
use omochi_renderer_core::Node;

impl View<'_> {
    /// Children are measured in their actual egui layout. The next pass uses their
    /// intrinsic sizes to distribute free space, including nested weighted layouts.
    pub(super) fn flex(&mut self, ui: &mut Ui, node: &Node, row: bool, scroll: bool) {
        let available = ui.available_size();
        let axis = |v: Vec2| if row { v.x } else { v.y };
        let cross = |v: Vec2| if row { v.y } else { v.x };
        let dimensions = |a, b| if row { vec2(a, b) } else { vec2(b, a) };
        let origin = ui.cursor().min;
        let cache = self.mount.with((&node.key, "intrinsic"));
        let previous = ui
            .data(|d| d.get_temp::<Vec<Vec2>>(cache))
            .unwrap_or_default();
        let count = node.children.len();
        let justify = string(node, "justify");
        let align = string(node, "align");
        let explicit_weight =
            |child: &Node| child.props["weight"].as_f64().unwrap_or(0.).max(0.) as f32;
        let has_weights = node.children.iter().any(|n| explicit_weight(n) > 0.);
        let weight = |child: &Node| {
            // Without explicit weights, responsive media share the row after its fixed children.
            if row
                && !scroll
                && !has_weights
                && (matches!(child.kind.as_str(), "AudioPlayer" | "Video")
                    || child.kind == "Image"
                        && !matches!(string(child, "variant"), "icon" | "avatar" | "smallFeature"))
            {
                1.
            } else {
                explicit_weight(child)
            }
        };
        let weights = node.children.iter().map(weight).sum::<f32>();
        let natural: Vec<_> = (0..count)
            .map(|i| previous.get(i).copied().unwrap_or_default())
            .collect();
        let total = natural
            .iter()
            .zip(&node.children)
            .filter(|(_, n)| weight(n) == 0.)
            .map(|(s, _)| axis(*s))
            .sum::<f32>();
        let distribute = !scroll
            && axis(available).is_finite()
            && (row || weights > 0. || !matches!(justify, "" | "start"));
        let space = if distribute {
            (axis(available) - total).max(0.)
        } else {
            0.
        };
        let n = count.max(1) as f32;
        let (mut offset, gap) = if weights > 0. {
            (0., 0.)
        } else {
            match justify {
                "center" => (space / 2., 0.),
                "end" => (space, 0.),
                "spaceBetween" if count > 1 => (0., space / (n - 1.)),
                "spaceEvenly" => (space / (n + 1.), space / (n + 1.)),
                "spaceAround" => (space / (2. * n), space / n),
                _ => (0., 0.),
            }
        };
        let natural_cross = natural.iter().map(|s| cross(*s)).fold(0_f32, f32::max);
        let cross_size = if row { natural_cross } else { cross(available) };
        let mut measured = Vec::with_capacity(count);
        let mut extent = Vec2::ZERO;
        let mut remaining = total;
        for (i, child) in node.children.iter().enumerate() {
            let w = weight(child);
            if w == 0.0 {
                remaining -= axis(natural[i]);
            }
            let assigned = if weights > 0. && w > 0. && distribute {
                Some(space * w / weights)
            } else if justify == "stretch" && distribute {
                Some(axis(natural[i]) + space / n)
            } else {
                None
            };
            let cross_offset = match align {
                "center" => (cross_size - cross(natural[i])).max(0.) / 2.,
                "end" => (cross_size - cross(natural[i])).max(0.),
                _ => 0.,
            };
            let max_axis = assigned.unwrap_or_else(|| {
                if scroll && row {
                    ui.ctx().content_rect().width()
                } else {
                    (axis(available) - offset - remaining.max(0.)).max(1.)
                }
            });
            let max_cross = if row {
                if cross_size > 0. {
                    cross_size
                } else {
                    cross(available)
                }
            } else {
                cross(available)
            };
            let top = origin + dimensions(offset, cross_offset);
            let mut slot = ui.new_child(
                UiBuilder::new()
                    .max_rect(Rect::from_min_size(top, dimensions(max_axis, max_cross)))
                    .layout(Layout::top_down(Align::Min)),
            );
            if !row && matches!(align, "" | "stretch") && available.x.is_finite() {
                slot.set_min_width(available.x.max(0.));
            }
            if row && matches!(align, "" | "stretch") && cross_size.is_finite() {
                slot.set_min_height(cross_size);
            }
            if let Some(marker) = node.list_marker(i) {
                slot.horizontal_top(|ui| {
                    ui.label(marker);
                    ui.vertical(|ui| self.draw(ui, child));
                });
            } else {
                self.draw(&mut slot, child);
            }
            let size = slot.min_rect().size();
            measured.push(size);
            offset += assigned.unwrap_or(axis(size)) + gap;
            extent = extent
                .max((slot.min_rect().max - origin).max(dimensions((offset - gap).max(0.), 0.)));
        }
        if row && distribute {
            extent.x = extent.x.max(available.x);
        }
        if !row && distribute {
            extent.y = extent.y.max(available.y);
        }
        if measured != previous {
            ui.data_mut(|d| d.insert_temp(cache, measured));
            ui.ctx().request_repaint();
        }
        ui.advance_cursor_after_rect(Rect::from_min_size(pos2(origin.x, origin.y), extent));
    }
}
