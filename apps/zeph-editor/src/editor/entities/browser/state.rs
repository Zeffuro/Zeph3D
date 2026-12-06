use eframe::egui::{self, Pos2, Stroke, vec2};
use zeph_render::EntityEditorState;

use crate::editor::theme;

const CONTROL_WIDTH: f32 = 22.0;

pub(super) fn row_controls_width(ui: &egui::Ui) -> f32 {
    2.0 * (CONTROL_WIDTH + ui.spacing().item_spacing.x)
}

pub(super) fn visibility_status(hidden: bool, inherited: bool) -> Option<&'static str> {
    match (hidden, inherited) {
        (true, true) => Some("Hidden here and by a parent"),
        (true, false) => Some("Hidden in the editor viewport"),
        (false, true) => Some("Hidden by a parent"),
        (false, false) => None,
    }
}

pub(super) fn menu_controls(
    ui: &mut egui::Ui,
    mut state: EntityEditorState,
    focus_first: bool,
) -> Option<EntityEditorState> {
    let visibility = if state.hidden {
        "Show in Scene"
    } else {
        "Hide in Scene"
    };
    let lock = if state.locked {
        "Unlock selection"
    } else {
        "Lock selection"
    };
    let visibility = ui.button(visibility);
    if focus_first {
        visibility.request_focus();
    }
    let visibility_clicked = visibility.clicked();
    let lock_clicked = ui.button(lock).clicked();
    if visibility_clicked || lock_clicked {
        state.hidden ^= visibility_clicked;
        state.locked ^= lock_clicked;
        ui.close();
        Some(state)
    } else {
        None
    }
}

pub(super) fn row_controls(
    ui: &mut egui::Ui,
    height: f32,
    mut state: EntityEditorState,
    inherited: bool,
) -> Option<EntityEditorState> {
    let visibility = if state.hidden { "Show" } else { "Hide" };
    let visibility_tip = match (state.hidden, inherited) {
        (true, true) => "Show when the parent is visible",
        (true, false) => "Show in the editor viewport",
        (false, true) => "Hidden by a parent. Hide this entity too",
        (false, false) => "Hide in the editor viewport",
    };
    let show_hide = control(ui, height, "visibility", visibility, visibility_tip);
    if ui.is_rect_visible(show_hide.rect) {
        let color = if state.hidden || inherited {
            theme::hidden(ui)
        } else {
            ui.style().interact(&show_hide).fg_stroke.color
        };
        paint_eye(
            ui.painter(),
            show_hide.rect.center(),
            Stroke::new(1.25, color),
            state.hidden || inherited,
        );
    }

    let lock = if state.locked { "Unlock" } else { "Lock" };
    let lock_row = control(
        ui,
        height,
        "lock",
        lock,
        if state.locked {
            "Unlock for selection"
        } else {
            "Lock against selection"
        },
    );
    if ui.is_rect_visible(lock_row.rect) {
        let color = if state.locked {
            theme::locked(ui)
        } else {
            ui.style().interact(&lock_row).fg_stroke.color
        };
        paint_lock(
            ui.painter(),
            lock_row.rect.center(),
            Stroke::new(1.25, color),
            state.locked,
        );
    }
    if show_hide.clicked() {
        state.hidden = !state.hidden;
        Some(state)
    } else if lock_row.clicked() {
        state.locked = !state.locked;
        Some(state)
    } else {
        None
    }
}

fn control(ui: &mut egui::Ui, height: f32, id: &str, label: &str, tooltip: &str) -> egui::Response {
    let (_, rect) = ui.allocate_space(vec2(CONTROL_WIDTH, height));
    let response = ui.interact(rect, ui.id().with(id), egui::Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
    });
    if ui.is_rect_visible(rect)
        && (response.hovered() || response.has_focus() || response.is_pointer_button_down_on())
    {
        let visuals = ui.style().interact(&response);
        ui.painter().rect(
            rect,
            visuals.corner_radius,
            visuals.weak_bg_fill,
            visuals.bg_stroke,
            egui::StrokeKind::Inside,
        );
    }
    response.on_hover_text(tooltip)
}

fn paint_eye(painter: &egui::Painter, center: Pos2, stroke: Stroke, hidden: bool) {
    painter.add(egui::Shape::ellipse_stroke(center, vec2(6.5, 3.75), stroke));
    if hidden {
        let slash = vec2(5.5, -5.0);
        painter.line_segment([center - slash, center + slash], stroke);
    } else {
        painter.circle_filled(center, 1.65, stroke.color);
    }
}

fn paint_lock(painter: &egui::Painter, center: Pos2, stroke: Stroke, locked: bool) {
    let at = |x, y| center + vec2(x, y);
    let body_top = -0.5;
    let mut shackle = vec![
        at(-3.0, body_top),
        at(-3.0, -3.0),
        at(-2.5, -4.5),
        at(-1.3, -5.5),
        at(1.3, -5.5),
        at(2.5, -4.5),
        at(3.0, -3.0),
    ];
    if locked {
        shackle.push(at(3.0, body_top));
    }
    painter.add(egui::Shape::line(shackle, stroke));
    let body = egui::Rect::from_min_size(at(-5.0, body_top), vec2(10.0, 6.0));
    painter.rect_stroke(body, 1, stroke, egui::StrokeKind::Inside);
    painter.circle_filled(body.center(), 0.85, stroke.color);
}
