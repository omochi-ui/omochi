use super::string;
use egui::{Color32, Id, Pos2, Rect, Response, TextureHandle, TextureOptions, Ui, Vec2, vec2};
use omochi_renderer_core::Node;
use omochi_renderer_media::{Player, RgbaImage, icon, load_image};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, mpsc},
    time::Duration,
};

enum Resource {
    Loading(Arc<Mutex<Option<Result<RgbaImage, String>>>>),
    Picture(TextureHandle),
    Player(Mutex<Player>, Option<TextureHandle>),
    Error(String),
}
struct Entry {
    source: Id,
    last_pass: u64,
    resource: Resource,
}
#[derive(Default)]
struct MediaCache(HashMap<(egui::ViewportId, Id), Entry>);
impl egui::Plugin for MediaCache {
    fn debug_name(&self) -> &'static str {
        "omochi media"
    }
    fn on_end_pass(&mut self, ui: &mut Ui) {
        let viewport = ui.ctx().viewport_id();
        let pass = ui.ctx().cumulative_pass_nr();
        self.0
            .retain(|(v, _), entry| *v != viewport || entry.last_pass == pass);
    }
}

type Task = Box<dyn FnOnce() + Send + 'static>;
fn images() -> &'static mpsc::SyncSender<Task> {
    static WORK: std::sync::OnceLock<mpsc::SyncSender<Task>> = std::sync::OnceLock::new();
    WORK.get_or_init(|| {
        let (tx, rx) = mpsc::sync_channel::<Task>(64);
        let rx = Arc::new(Mutex::new(rx));
        for _ in 0..4 {
            let rx = rx.clone();
            std::thread::spawn(move || {
                loop {
                    let job = rx.lock().unwrap_or_else(|e| e.into_inner()).recv();
                    match job {
                        Ok(job) => job(),
                        Err(_) => break,
                    }
                }
            });
        }
        tx
    })
}
fn texture(ui: &Ui, id: Id, image: RgbaImage) -> TextureHandle {
    ui.ctx().load_texture(
        format!("omochi-{id:?}"),
        egui::ColorImage::from_rgba_unmultiplied(
            [image.width as usize, image.height as usize],
            &image.pixels,
        ),
        TextureOptions::LINEAR,
    )
}

pub(super) fn show(ui: &mut Ui, node: &Node, id: Id) -> Option<Response> {
    let url = string(node, "url");
    let kind = node.kind.as_str();
    if kind != "Icon" && url.is_empty() {
        return None;
    }
    let tint = ui.visuals().text_color();
    let source = if kind == "Icon" {
        Id::unique((node.props["name"].to_string(), tint))
    } else {
        Id::unique((kind, url))
    };
    let ctx = ui.ctx().clone();
    let plugin = ctx.plugin_or_default::<MediaCache>();
    let slot = (ctx.viewport_id(), id);
    let previous = plugin.lock().0.remove(&slot).filter(|e| e.source == source);
    let mut resource = previous.map(|e| e.resource).unwrap_or_else(|| match kind {
        "Icon" => match icon(&node.props["name"], [tint.r(), tint.g(), tint.b()], 48) {
            Ok(i) => Resource::Picture(texture(ui, id, i)),
            Err(e) => Resource::Error(e),
        },
        "Image" => {
            let ready = Arc::new(Mutex::new(None));
            let send = Arc::downgrade(&ready);
            let url = url.to_owned();
            let ctx = ctx.clone();
            if images()
                .try_send(Box::new(move || {
                    if let Some(send) = send.upgrade() {
                        *send.lock().unwrap_or_else(|e| e.into_inner()) = Some(load_image(&url));
                        ctx.request_repaint();
                    }
                }))
                .is_err()
            {
                Resource::Error("Too many image requests".into())
            } else {
                Resource::Loading(ready)
            }
        }
        _ => match Player::open(url, kind == "Video") {
            Ok(p) => Resource::Player(Mutex::new(p), None),
            Err(e) => Resource::Error(e),
        },
    });
    if let Resource::Loading(state) = &resource {
        let result = state.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(result) = result {
            resource = match result {
                Ok(i) => Resource::Picture(texture(ui, id, i)),
                Err(e) => Resource::Error(e),
            };
        }
    }
    let r = match &mut resource {
        Resource::Loading(_) => ui.spinner(),
        Resource::Error(e) => ui.colored_label(ui.visuals().error_fg_color, e.as_str()),
        Resource::Picture(t) => {
            let w = ui.available_width().clamp(1., 4096.);
            let size = if kind == "Icon" {
                Vec2::splat(24.)
            } else {
                match string(node, "variant") {
                    "icon" => Vec2::splat(24.),
                    "avatar" => Vec2::splat(40.),
                    "smallFeature" => Vec2::splat(100.),
                    "header" => vec2(w, 200.),
                    "largeFeature" => vec2(w, (w * 0.65).min(400.)),
                    _ => vec2(w.min(300.), 200.),
                }
            };
            let (rect, r) = ui.allocate_exact_size(size, egui::Sense::hover());
            let intrinsic = t.size_vec2();
            let ratios = size / intrinsic;
            let scaled = match string(node, "fit") {
                "contain" => intrinsic * ratios.min_elem(),
                "cover" => intrinsic * ratios.max_elem(),
                "scaleDown" => intrinsic * ratios.min_elem().min(1.),
                "none" => intrinsic,
                _ => size,
            };
            let target = Rect::from_center_size(rect.center(), scaled);
            let clipped = rect.intersect(target);
            let uv = Rect::from_min_max(
                ((clipped.min - target.min) / scaled).to_pos2(),
                ((clipped.max - target.min) / scaled).to_pos2(),
            );
            let radius = if string(node, "variant") == "avatar" {
                20
            } else {
                0
            };
            egui::Image::new((t.id(), clipped.size()))
                .uv(uv)
                .corner_radius(radius)
                .paint_at(ui, clipped);
            r.widget_info(|| {
                egui::WidgetInfo::labeled(
                    egui::Role::Image,
                    ui.is_enabled(),
                    string(node, "description"),
                )
            });
            r
        }
        Resource::Player(player, frame) => {
            let player = player.get_mut().unwrap_or_else(|e| e.into_inner());
            let result = ui.vertical(|ui| {
                if !string(node, "description").is_empty() {
                    ui.label(string(node, "description"));
                }
                if kind == "Video" {
                    let (width, height) = player.dimensions().unwrap_or((16, 9));
                    let w = ui.available_width().clamp(1., 1920.);
                    let size = vec2(w, (w * height as f32 / width as f32).clamp(1., 1080.));
                    let (pw, ph) = (size.x.ceil() as u32, size.y.ceil() as u32);
                    if let Some(pixels) = player.frame(pw, ph) {
                        let img = egui::ColorImage::from_rgba_unmultiplied(
                            [pw as usize, ph as usize],
                            &pixels,
                        );
                        if let Some(t) = frame {
                            t.set(img, TextureOptions::LINEAR);
                        } else {
                            *frame = Some(ctx.load_texture(
                                format!("video-{id:?}"),
                                img,
                                TextureOptions::LINEAR,
                            ));
                        }
                    }
                    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
                    if let Some(t) = frame {
                        ui.painter().image(
                            t.id(),
                            rect,
                            Rect::from_min_max(Pos2::ZERO, Pos2::new(1., 1.)),
                            Color32::WHITE,
                        );
                    } else {
                        ui.painter().rect_filled(rect, 0, Color32::BLACK);
                    }
                }
                if let Some(err) = player.error() {
                    ui.colored_label(ui.visuals().error_fg_color, err);
                    return;
                }
                ui.horizontal(|ui| {
                    let paused = player.paused();
                    if ui.button(if paused { "Play" } else { "Pause" }).clicked() {
                        let _ = player.set_paused(!paused);
                    }
                    let duration = player.duration();
                    if duration > 0. {
                        let mut position = player.position();
                        ui.spacing_mut().slider_width =
                            (ui.available_width() - 52.).clamp(16., 160.);
                        let slider =
                            ui.add(egui::Slider::new(&mut position, 0.0..=duration).suffix(" s"));
                        slider.ctx.accesskit_node_builder(slider.id, |a| {
                            a.set_label("Playback position")
                        });
                        if slider.changed() {
                            let _ = player.seek(position);
                        }
                    }
                });
                if !player.paused()
                    || player.duration() == 0.
                    || (kind == "Video" && player.dimensions().is_none())
                {
                    ctx.request_repaint_after(Duration::from_millis(33));
                }
            });
            result.response
        }
    };
    plugin.lock().0.insert(
        slot,
        Entry {
            source,
            last_pass: ctx.cumulative_pass_nr(),
            resource,
        },
    );
    Some(r)
}
