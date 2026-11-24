use eframe::egui;
use zeph_render::{NavigationBakeSettings, NavigationBakeStatus, NavigationSettings};

pub(super) fn settings(ui: &mut egui::Ui, draft: &mut Option<NavigationBakeSettings>) {
    let mut enabled = draft.is_some();
    if ui.checkbox(&mut enabled, "Bake from terrain").changed() {
        *draft = enabled.then(NavigationBakeSettings::default);
    }
    if let Some(bake) = draft {
        ui.label("The terrain supplies the grid bounds and cell size.");
        ui.horizontal_wrapped(|ui| {
            ui.label("Maximum slope");
            ui.add(
                egui::DragValue::new(&mut bake.max_slope_degrees)
                    .range(0.0..=70.0)
                    .speed(0.5)
                    .suffix("°"),
            );
        });
        ui.horizontal_wrapped(|ui| {
            ui.label("Agent radius");
            ui.add(
                egui::DragValue::new(&mut bake.agent_radius)
                    .range(0.0..=4.0)
                    .speed(0.05)
                    .suffix(" m"),
            );
        });
    }
}

pub(super) fn rebuild_button(
    ui: &mut egui::Ui,
    status: &NavigationBakeStatus,
    changed: bool,
) -> bool {
    let label = match status {
        NavigationBakeStatus::Stale | NavigationBakeStatus::Ready => "Rebuild navigation",
        _ => "Bake navigation",
    };
    let missing = matches!(status, NavigationBakeStatus::MissingTerrain);
    let button = ui.add_enabled(!missing && !changed, egui::Button::new(label));
    if missing {
        button.on_disabled_hover_text("Add terrain to the active scene first")
    } else {
        button.on_disabled_hover_text("Apply or revert the board settings first")
    }
    .clicked()
}

pub(super) fn preview(
    ui: &mut egui::Ui,
    board: &NavigationSettings,
    status: &NavigationBakeStatus,
) {
    let label = match status {
        NavigationBakeStatus::Disabled => return,
        NavigationBakeStatus::NeedsBake => "Navigation needs a terrain bake",
        NavigationBakeStatus::Stale => "Saved navigation bake is stale",
        NavigationBakeStatus::Ready => "Navigation bake is ready",
        NavigationBakeStatus::MissingTerrain => "Terrain is missing",
    };
    ui.separator();
    ui.label(label);
    let Some(data) = board.bake.as_ref().and_then(|bake| bake.data.as_ref()) else {
        return;
    };
    let width = f32::from(data.grid.width);
    let height = f32::from(data.grid.height);
    if width == 0.0 || height == 0.0 {
        return;
    }
    let ready = matches!(status, NavigationBakeStatus::Ready);
    if ready {
        ui.label("In Play, Ctrl + right-click toggles a temporary blocker.");
    }
    let (open, blocked) = if ready {
        (
            egui::Color32::from_rgb(63, 135, 125),
            egui::Color32::from_rgb(62, 42, 42),
        )
    } else {
        (egui::Color32::from_gray(109), egui::Color32::from_gray(52))
    };
    ui.label(format!(
        "{} × {} cells · {} blocked",
        data.grid.width,
        data.grid.height,
        data.blocked.len(),
    ));
    let cell_size = (ui.available_width().min(300.0) / width).min(160.0 / height);
    if cell_size <= 0.0 {
        return;
    }
    let (response, painter) =
        ui.allocate_painter(egui::vec2(width, height) * cell_size, egui::Sense::hover());
    painter.rect_filled(response.rect, 0.0, open);
    for cell in &data.blocked {
        let min = response.rect.min + egui::vec2(f32::from(cell.x), f32::from(cell.z)) * cell_size;
        painter.rect_filled(
            egui::Rect::from_min_size(min, egui::Vec2::splat(cell_size)),
            0.0,
            blocked,
        );
    }
    if let Some(position) = response.hover_pos() {
        let cell = (position - response.rect.min) / cell_size;
        let x = (cell.x as u16).min(data.grid.width - 1);
        let z = (cell.y as u16).min(data.grid.height - 1);
        let state = if data.blocked.iter().any(|cell| cell.x == x && cell.z == z) {
            "Blocked"
        } else {
            "Open"
        };
        response.on_hover_text(format!("({x}, {z}) · {state}"));
    }
    ui.horizontal_wrapped(|ui| {
        swatch(ui, open, "Open");
        swatch(ui, blocked, "Blocked");
        ui.label("+X right · +Z down");
    });
}

fn swatch(ui: &mut egui::Ui, color: egui::Color32, label: &str) {
    let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(10.0), egui::Sense::hover());
    ui.painter().rect_filled(rect, 1.0, color);
    ui.label(label);
}
