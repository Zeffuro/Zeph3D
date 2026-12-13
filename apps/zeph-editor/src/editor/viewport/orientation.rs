use eframe::egui::{self, Align2, Color32, Event, Rect, Stroke, Vec2, vec2};
use zeph_render::{EditorCamera, EditorProjection};

use crate::editor::{
    Editor,
    navigation::{
        CameraCommand,
        axis_picker::{AXES, RING_DIRECTIONS},
    },
    theme,
};

const SIZE: Vec2 = vec2(108.0, 134.0);
const MARGIN: f32 = 8.0;

impl Editor {
    pub(super) fn viewport_orientation(
        &mut self,
        ui: &egui::Ui,
        response: &egui::Response,
    ) -> bool {
        let id = response.id.with("orientation");
        let orbit_id = id.with("orbit");
        let orbiting = self.navigation.captured_by(orbit_id);
        let captured = self.has_gesture() || (self.navigation.capturing() && !orbiting);
        let camera = (!self.play.active()
            && !self.showing_recipe_preview()
            && self.runtime_ui_preview().is_none())
        .then(|| self.editor_camera())
        .flatten();
        let mut bounds = None;
        let mut orbit_handled = false;
        if let Some(camera) = camera
            && let Some(area) = self.orientation_bounds(response)
        {
            bounds = Some(area);
            let enabled = !captured
                && self.scene_navigation_enabled()
                && response.enabled()
                && !ui.ctx().any_popup_open()
                && ui
                    .ctx()
                    .memory(|memory| memory.allows_interaction(response.layer_id));
            let (command, orbit) = show(ui, id, area, camera, enabled);
            if !captured
                && (orbiting || (enabled && ui.input(|input| input.pointer.primary_pressed())))
            {
                match self.interact_orientation_orbit(ui, &orbit) {
                    Ok(handled) => orbit_handled = handled,
                    Err(error) => {
                        self.error = Some(format!("Camera: {error:#}"));
                        orbit_handled = true;
                    }
                }
            }
            if let Some(command) = command.filter(|_| !orbit_handled) {
                if let Err(error) = self.navigate(command) {
                    self.error = Some(format!("Camera: {error:#}"));
                }
                ui.ctx().request_repaint();
            }
        } else if orbiting {
            self.navigation.abandon_capture();
        }
        let overlay_blocks = blocks_viewport(ui, id.with("buttons"), bounds, captured);
        orbit_handled || overlay_blocks
    }

    fn orientation_bounds(&self, response: &egui::Response) -> Option<Rect> {
        let monitor = self.camera_monitor_bounds(response.interact_rect);
        place_widget(
            response.interact_rect,
            self.scene_hud(response.rect),
            monitor,
        )
    }
}

fn widget_bounds(scene: Rect) -> Option<Rect> {
    (scene.width() >= SIZE.x + MARGIN && scene.height() >= SIZE.y + MARGIN)
        .then(|| Rect::from_min_size(scene.right_top() + vec2(-SIZE.x - MARGIN, MARGIN), SIZE))
}

fn place_widget(
    scene: Rect,
    occupied: impl Iterator<Item = Rect> + Clone,
    monitor: Option<Rect>,
) -> Option<Rect> {
    let start = widget_bounds(scene)?;
    let left = (scene.left() + MARGIN).min(start.left());
    let bottom = (scene.bottom() - MARGIN - SIZE.y).max(start.top());
    let middle = f32::midpoint(start.top(), bottom);
    [start.left(), left]
        .into_iter()
        .flat_map(|x| {
            [start.top(), bottom, middle].map(|y| Rect::from_min_size(egui::pos2(x, y), SIZE))
        })
        .find(|area| {
            !monitor.is_some_and(|rect| rect.intersects(*area))
                && !occupied
                    .clone()
                    .any(|rect| rect.intersects(area.expand(2.0)))
        })
}

fn show(
    ui: &egui::Ui,
    id: egui::Id,
    bounds: Rect,
    camera: EditorCamera,
    enabled: bool,
) -> (Option<CameraCommand>, egui::Response) {
    let clip = ui.clip_rect();
    egui::Area::new(id)
        .order(egui::Order::Middle)
        .fixed_pos(bounds.min)
        .default_size(bounds.size())
        .constrain(false)
        .interactable(enabled)
        .enabled(enabled)
        .show(ui.ctx(), |ui| {
            let rect = Rect::from_min_size(ui.min_rect().min, SIZE);
            ui.set_min_size(SIZE);
            ui.set_clip_rect(clip.intersect(rect));
            let visuals = ui.visuals();
            let frame = visuals.widgets.noninteractive.bg_stroke;
            ui.painter().rect(
                rect.shrink(1.0),
                7.0,
                visuals.panel_fill,
                frame,
                egui::StrokeKind::Inside,
            );
            let center = rect.center_top() + vec2(0.0, 46.0);
            ui.painter().circle_stroke(center, 30.0, frame);
            let orbit = ui
                .interact(
                    Rect::from_center_size(center, vec2(32.0, 28.0)),
                    id.with("orbit"),
                    egui::Sense::drag(),
                )
                .on_hover_cursor(egui::CursorIcon::Grab)
                .on_hover_text("Drag to orbit");
            let colors = theme::rgb_channels(ui);
            draw_basis(ui, center, camera, colors);

            let mut action = None;
            let active = camera.axis_view();
            for ((axis, direction), color) in AXES.into_iter().zip(RING_DIRECTIONS).zip(colors) {
                let offset = direction * 34.0;
                for (center, (view, name, sign)) in [
                    (center + offset, axis.forward),
                    (center - offset, axis.reverse),
                ] {
                    let label = format!("{name} ({sign})");
                    let selected = active == Some(view);
                    let button = egui::Button::selectable(
                        selected,
                        egui::RichText::new(sign).strong().color(color),
                    );
                    let response = ui.put(Rect::from_center_size(center, vec2(25.0, 21.0)), button);
                    response.widget_info(|| {
                        egui::WidgetInfo::selected(
                            egui::WidgetType::Button,
                            enabled,
                            selected,
                            &label,
                        )
                    });
                    if response.on_hover_text(label).clicked() {
                        action = Some(CameraCommand::AxisView { view });
                    }
                }
            }
            let (current, next, toggle) = match camera.projection() {
                EditorProjection::Perspective => {
                    ("Perspective", "orthographic", CameraCommand::Orthographic)
                }
                EditorProjection::Orthographic => {
                    ("Orthographic", "perspective", CameraCommand::Perspective)
                }
            };
            if ui
                .put(
                    Rect::from_center_size(
                        rect.center_bottom() - vec2(0.0, 34.0),
                        vec2(100.0, 20.0),
                    ),
                    egui::Button::new(egui::RichText::new(current).small()),
                )
                .on_hover_text(format!("Switch to {next} projection"))
                .clicked()
            {
                action = Some(toggle);
            }
            if ui
                .put(
                    Rect::from_center_size(
                        rect.center_bottom() - vec2(0.0, 12.0),
                        vec2(100.0, 20.0),
                    ),
                    egui::Button::new(egui::RichText::new("Center on Origin").small()),
                )
                .on_hover_text(
                    "Center the editor camera on (0, 0, 0) at the current angle and zoom.",
                )
                .clicked()
            {
                action = Some(CameraCommand::CenterOnOrigin);
            }
            (action, orbit)
        })
        .inner
}

fn draw_basis(ui: &egui::Ui, center: egui::Pos2, camera: EditorCamera, colors: [Color32; 3]) {
    let view = camera.rotation().conjugate();
    let vectors = AXES.map(|axis| view * axis.vector);
    let mut axes = std::array::from_fn::<_, 3, _>(|index| {
        (vectors[index], colors[index], ["X", "Y", "Z"][index])
    });
    axes.sort_by(|(left, _, _), (right, _, _)| left.z.total_cmp(&right.z));
    let font = egui::FontId::proportional(8.0);
    for (direction, color, label) in axes {
        let delta = vec2(direction.x, -direction.y) * 19.0;
        let tip = center + delta;
        ui.painter()
            .line_segment([center, tip], Stroke::new(1.7, color));
        if delta.length_sq() >= 64.0 {
            ui.painter()
                .text(tip, Align2::CENTER_CENTER, label, font.clone(), color);
        } else {
            ui.painter()
                .circle_stroke(tip, 2.8, Stroke::new(1.4, color));
        }
    }
}

pub(super) fn blocks_viewport(
    ui: &egui::Ui,
    id: egui::Id,
    bounds: Option<Rect>,
    captured: bool,
) -> bool {
    let previous = ui.data(|data| data.get_temp::<u8>(id)).unwrap_or_default();
    let (blocked, next) = ui.input(|input| {
        let mut owned = previous;
        let mut blocked = owned != 0;
        let within = |point| bounds.is_some_and(|rect| rect.contains(point));
        for event in &input.events {
            match *event {
                Event::PointerButton {
                    pos,
                    button,
                    pressed,
                    ..
                } => {
                    let bit = 1u8 << (button as u8);
                    if !captured && within(pos) {
                        blocked = true;
                        if pressed {
                            owned |= bit;
                        }
                    }
                    if !pressed {
                        owned &= !bit;
                    }
                }
                Event::PointerGone | Event::WindowFocused(false) => owned = 0,
                _ => {}
            }
        }
        if !input.focused || !input.pointer.any_down() {
            owned = 0;
        }
        let hovering = !input.pointer.any_down() && input.pointer.hover_pos().is_some_and(within);
        (blocked || hovering, owned)
    });
    if next != previous {
        ui.data_mut(|data| data.insert_temp(id, next));
    }
    blocked && !captured
}

#[cfg(test)]
mod tests;
