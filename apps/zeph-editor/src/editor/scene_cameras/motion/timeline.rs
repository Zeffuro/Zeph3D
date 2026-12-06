use eframe::egui;
use zeph_render::CameraKey;

pub(super) fn select_key(
    ui: &mut egui::Ui,
    keys: &[CameraKey],
    duration: f32,
    selected: usize,
) -> Option<usize> {
    let (area, graphic) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 18.0), egui::Sense::click());
    let track = area.shrink2(egui::vec2(7.0, 0.0));
    let y = area.center().y;
    let key_x = |key: &CameraKey| egui::lerp(track.x_range(), key.time / duration);
    let target = graphic.hover_pos().and_then(|pointer| {
        keys.iter()
            .enumerate()
            .min_by(|(_, a), (_, b)| {
                (key_x(a) - pointer.x)
                    .abs()
                    .total_cmp(&(key_x(b) - pointer.x).abs())
            })
            .filter(|(_, key)| (key_x(key) - pointer.x).abs() <= 7.0)
            .map(|(index, _)| index)
    });
    let painter = ui.painter_at(area);
    let track_color = ui.visuals().text_color().gamma_multiply(0.35);
    painter.hline(track.x_range(), y, egui::Stroke::new(1.0, track_color));
    for (index, key) in keys.iter().enumerate() {
        let active = selected == index || target == Some(index);
        let color = if active {
            ui.visuals().selection.stroke.color
        } else {
            ui.visuals().widgets.inactive.fg_stroke.color
        };
        painter.circle_filled(
            egui::pos2(key_x(key), y),
            if active { 4.5 } else { 3.0 },
            color,
        );
    }
    if let Some(index) = target {
        let clicked = graphic.clicked();
        graphic.on_hover_text(format!("Key {} at {:.3} s", index + 1, keys[index].time));
        clicked.then_some(index)
    } else {
        None
    }
}
