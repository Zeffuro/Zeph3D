use eframe::egui::{self, Pos2, Stroke, vec2};

use super::TransformTool;

pub(super) fn button(
    ui: &mut egui::Ui,
    tool: TransformTool,
    selected: bool,
    shortcut: Option<egui::KeyboardShortcut>,
) -> egui::Response {
    let (response, stroke) = icon_button(ui, tool.label(), selected);
    let center = response.rect.center();
    let point = |x, y| center + vec2(x, y);
    let painter = ui.painter();
    let line = |points: &[Pos2]| painter.add(egui::Shape::line(points.to_vec(), stroke));
    match tool {
        TransformTool::Select => {
            line(&[
                point(-4.5, -6.0),
                point(-4.5, 5.5),
                point(-1.0, 2.5),
                point(2.0, 6.0),
                point(3.5, 4.5),
                point(1.1, 0.8),
                point(5.5, 0.6),
                point(-4.5, -6.0),
            ]);
        }
        TransformTool::Move => {
            for axis in [
                vec2(1.0, 0.0),
                vec2(-1.0, 0.0),
                vec2(0.0, 1.0),
                vec2(0.0, -1.0),
            ] {
                let tip = center + axis * 6.0;
                let neck = tip - axis * 2.7;
                let wing = vec2(axis.y, -axis.x) * 2.5;
                painter.line_segment([center, tip], stroke);
                line(&[neck + wing, tip, neck - wing]);
            }
        }
        TransformTool::Rotate => {
            line(&[
                point(5.0, -2.0),
                point(2.0, -5.5),
                point(-2.2, -5.5),
                point(-5.4, -2.2),
                point(-5.4, 2.2),
                point(-2.2, 5.5),
                point(2.5, 5.5),
                point(5.0, 3.5),
            ]);
            line(&[point(5.2, -6.0), point(5.0, -2.0), point(1.2, -2.0)]);
        }
        TransformTool::Scale => {
            line(&[
                point(-5.5, 6.0),
                point(-5.5, 1.0),
                point(-0.5, 1.0),
                point(-0.5, 6.0),
                point(-5.5, 6.0),
            ]);
            painter.line_segment([point(-0.5, 1.0), point(5.5, -5.0)], stroke);
            line(&[point(0.5, -5.0), point(5.5, -5.0), point(5.5, 0.0)]);
        }
    }
    if let Some(shortcut) = shortcut {
        response.on_hover_text(format!(
            "{} ({})",
            tool.label(),
            ui.ctx().format_shortcut(&shortcut)
        ))
    } else {
        response.on_hover_text(tool.label())
    }
}

pub(super) fn sculpt_button(ui: &mut egui::Ui, selected: bool) -> egui::Response {
    let (response, stroke) = icon_button(ui, "Sculpt terrain", selected);
    let center = response.rect.center();
    let point = |x, y| center + vec2(x, y);
    ui.painter().add(egui::Shape::line(
        vec![
            point(-8.0, 5.0),
            point(-2.0, -1.0),
            point(2.0, 2.0),
            point(7.5, 5.0),
        ],
        stroke,
    ));
    ui.painter()
        .line_segment([point(2.0, -2.0), point(7.0, -7.0)], stroke);
    ui.painter()
        .line_segment([point(0.0, -4.0), point(4.0, 0.0)], stroke);
    response.on_hover_text(
        "Sculpt terrain. Shift+drag lowers. Hold B+drag to resize or Shift+B+drag to adjust strength. Escape exits.",
    )
}

fn icon_button(ui: &mut egui::Ui, label: &str, selected: bool) -> (egui::Response, Stroke) {
    let response = ui.add_sized([25.0, 23.0], egui::Button::selectable(selected, ""));
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Button, ui.is_enabled(), selected, label)
    });
    let color = ui
        .style()
        .interact_selectable(&response, selected)
        .fg_stroke
        .color;
    (response, Stroke::new(1.25, color))
}
