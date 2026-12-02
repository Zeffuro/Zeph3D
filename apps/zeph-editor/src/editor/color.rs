use eframe::egui::{self, Color32, Stroke, ecolor};

#[derive(Clone, Copy, Default, PartialEq)]
enum Model {
    Rgb,
    #[default]
    Hsv,
    Hsl,
    Linear,
}

#[derive(Clone)]
struct Draft {
    source: [f32; 3],
    rgb: [f32; 3],
    hue: f32,
    saturation: f32,
    hex: String,
}

fn hex(rgb: [f32; 3]) -> String {
    let [r, g, b] = bytes(rgb);
    format!("#{r:02X}{g:02X}{b:02X}")
}

fn bytes(rgb: [f32; 3]) -> [u8; 3] {
    rgb.map(|channel| (channel.clamp(0.0, 1.0) * 255.0).round() as u8)
}

fn parse_hex(text: &str) -> Option<[f32; 3]> {
    let value = text.trim().trim_start_matches('#');
    if value.len() != 6 || !value.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let [_, r, g, b] = u32::from_str_radix(value, 16).ok()?.to_be_bytes();
    Some([r, g, b].map(|c| f32::from(c) / 255.0))
}

impl Draft {
    fn new(source: [f32; 3]) -> Self {
        let rgb = source.map(ecolor::gamma_from_linear);
        let (hue, saturation, _) = ecolor::hsv_from_rgb(rgb);
        Self {
            source,
            rgb,
            hue,
            saturation,
            hex: hex(rgb),
        }
    }

    fn hsv(&self) -> (f32, f32, f32) {
        let (_, _, v) = ecolor::hsv_from_rgb(self.rgb);
        (self.hue, self.saturation, v)
    }

    fn set_rgb(&mut self, rgb: [f32; 3]) {
        let (h, s, v) = ecolor::hsv_from_rgb(rgb);
        if v > 0.0 {
            self.saturation = s;
        }
        if s > 1e-6 {
            self.hue = h;
        }
        self.rgb = rgb;
        self.hex = hex(rgb);
    }
}

fn hsl_saturation(s: f32, v: f32) -> (f32, f32) {
    let light = v * (1.0 - s * 0.5);
    let span = light.min(1.0 - light);
    (if span > 0.0 { (v - light) / span } else { 0.0 }, light)
}

fn hsl_rgb(h: f32, s: f32, light: f32) -> [f32; 3] {
    let v = light + s * light.min(1.0 - light);
    let saturation = if v > 0.0 {
        2.0 * (1.0 - light / v)
    } else {
        0.0
    };
    ecolor::rgb_from_hsv((h, saturation, v))
}

fn swatch(rgb: [f32; 3]) -> Color32 {
    let [r, g, b] = bytes(rgb);
    Color32::from_rgb(r, g, b)
}

fn wheel(ui: &mut egui::Ui, draft: &mut Draft) {
    let (rect, response) =
        ui.allocate_exact_size(egui::Vec2::splat(138.0), egui::Sense::click_and_drag());
    let center = rect.center();
    let radius = rect.width() * 0.5 - 4.0;
    let (mut h, mut s, v) = draft.hsv();
    if (response.clicked() || response.dragged())
        && let Some(point) = response.interact_pointer_pos()
    {
        let vector = point - center;
        h = (vector.angle() / std::f32::consts::TAU).rem_euclid(1.0);
        s = (vector.length() / radius).min(1.0);
        draft.hue = h;
        draft.saturation = s;
        draft.set_rgb(ecolor::rgb_from_hsv((h, s, v)));
    }
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(center, Color32::WHITE);
    for i in 0..=72 {
        let hue = i as f32 / 72.0;
        let dir = egui::Vec2::angled(hue * std::f32::consts::TAU);
        mesh.colored_vertex(
            center + radius * dir,
            swatch(ecolor::rgb_from_hsv((hue, 1.0, 1.0))),
        );
        if i > 0 {
            mesh.add_triangle(0, i, i + 1);
        }
    }
    ui.painter().add(egui::Shape::mesh(mesh));
    let point = center + radius * s * egui::Vec2::angled(h * std::f32::consts::TAU);
    ui.painter()
        .circle_stroke(point, 5.0, Stroke::new(2.0, Color32::BLACK));
    ui.painter()
        .circle_stroke(point, 4.0, Stroke::new(1.5, Color32::WHITE));
    response.on_hover_text("Angle selects hue. Distance from the center selects saturation.");
}

fn sliders(ui: &mut egui::Ui, draft: &mut Draft, model: Model) {
    let (h, s, v) = draft.hsv();
    if matches!(model, Model::Rgb | Model::Linear) {
        let linear = model == Model::Linear;
        let mut values = if linear {
            draft.rgb.map(ecolor::linear_from_gamma)
        } else {
            draft.rgb.map(|n| n * 255.0)
        };
        let mut changed = false;
        for (label, channel) in ["Red", "Green", "Blue"].into_iter().zip(&mut values) {
            let max = if linear { 1.0 } else { 255.0 };
            let decimals = if linear { 3 } else { 0 };
            changed |= ui
                .add(
                    egui::Slider::new(channel, 0.0..=max)
                        .clamping(egui::SliderClamping::Edits)
                        .text(label)
                        .fixed_decimals(decimals)
                        .update_while_editing(false),
                )
                .changed();
        }
        if changed {
            draft.set_rgb(if linear {
                values.map(ecolor::gamma_from_linear)
            } else {
                values.map(|n| n / 255.0)
            });
        }
        return;
    }
    let hsl = model == Model::Hsl;
    let (s, level) = if hsl { hsl_saturation(s, v) } else { (s, v) };
    let mut values = [h * 360.0, s * 100.0, level * 100.0];
    let mut changed = false;
    for (i, label) in ["Hue", "Saturation", if hsl { "Lightness" } else { "Value" }]
        .into_iter()
        .enumerate()
    {
        let max = if i == 0 { 360.0 } else { 100.0 };
        changed |= ui
            .add(
                egui::Slider::new(&mut values[i], 0.0..=max)
                    .clamping(egui::SliderClamping::Edits)
                    .text(label)
                    .fixed_decimals(1)
                    .update_while_editing(false),
            )
            .changed();
    }
    if changed {
        let h = values[0] / 360.0;
        let s = values[1] / 100.0;
        let level = values[2] / 100.0;
        draft.hue = h;
        draft.set_rgb(if hsl {
            hsl_rgb(h, s, level)
        } else {
            ecolor::rgb_from_hsv((h, s, level))
        });
    }
}

/// Returns one linear RGB edit when a color gesture finishes.
pub(super) fn pick(ui: &mut egui::Ui, source: [f32; 3]) -> Option<[f32; 3]> {
    let id = ui.next_auto_id().with("color");
    let mut draft = ui
        .data_mut(|d| d.get_temp::<Draft>(id))
        .filter(|d| d.source == source)
        .unwrap_or_else(|| Draft::new(source));
    let response = ui
        .add(egui::Button::new("    ").fill(swatch(draft.rgb)))
        .on_hover_text("Choose color");
    let before = draft.rgb;
    let model_id = egui::Id::new("editor-color-model");
    let mut model = ui
        .data_mut(|d| d.get_temp::<Model>(model_id))
        .unwrap_or_default();
    let popup = egui::Popup::menu(&response)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            ui.horizontal(|ui| {
                for (choice, label) in [
                    (Model::Rgb, "RGB"),
                    (Model::Hsv, "HSV"),
                    (Model::Hsl, "HSL"),
                    (Model::Linear, "Linear"),
                ] {
                    ui.selectable_value(&mut model, choice, label);
                }
            });
            wheel(ui, &mut draft);
            sliders(ui, &mut draft, model);
            ui.horizontal(|ui| {
                ui.label("Hex (sRGB)");
                let field = ui.add(egui::TextEdit::singleline(&mut draft.hex).desired_width(80.0));
                field.lost_focus()
            })
            .inner
        });
    if popup.is_none_or(|p| p.inner) && draft.hex != hex(draft.rgb) {
        if !ui.input(|i| i.key_pressed(egui::Key::Escape))
            && let Some(rgb) = parse_hex(&draft.hex)
        {
            draft.set_rgb(rgb);
        } else {
            draft.hex = hex(draft.rgb);
        }
    }
    let source_rgb = source.map(ecolor::gamma_from_linear);
    let finished = !ui.input(|i| i.pointer.primary_down()) && draft.rgb != source_rgb;
    let result = finished.then(|| draft.rgb.map(ecolor::linear_from_gamma));
    if let Some(value) = result {
        draft.source = value;
        draft.rgb = value.map(ecolor::gamma_from_linear);
    }
    if before != draft.rgb {
        ui.ctx().request_repaint();
    }
    ui.data_mut(|d| {
        d.insert_temp(id, draft);
        d.insert_temp(model_id, model);
    });
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn displaying_color_models_preserves_the_unrounded_value() {
        let context = egui::Context::default();
        let mut draft = Draft::new([0.94, 0.014, 0.63]);
        let before = draft.rgb;
        for model in [Model::Rgb, Model::Hsv, Model::Hsl, Model::Linear] {
            let _ = context.run_ui(Default::default(), |ui| sliders(ui, &mut draft, model));
            assert_eq!(draft.rgb, before);
        }
    }

    #[test]
    fn display_color_models_agree_without_rounding_linear_storage() {
        for rgb in [
            [0.8, 0.21, 0.65],
            [0.0; 3],
            [1.0; 3],
            [0.359; 3],
            [0.03, 0.07, 0.05],
        ] {
            let (h, s, v) = ecolor::hsv_from_rgb(rgb);
            let (s, light) = hsl_saturation(s, v);
            for (a, b) in rgb.into_iter().zip(hsl_rgb(h, s, light)) {
                assert!((a - b).abs() < 1e-5);
            }
        }
        let entered = parse_hex("#808080").unwrap().map(ecolor::linear_from_gamma);
        assert!((entered[0] - 0.21586).abs() < 1e-4);
        assert_eq!(hex(entered.map(ecolor::gamma_from_linear)), "#808080");
        assert!(parse_hex("#88xx80").is_none());
    }
}
