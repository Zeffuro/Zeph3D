use eframe::egui::{self, Pos2, Rect, Stroke, StrokeKind, vec2};
use zeph_ui::{Flow, Node, Widget};

pub(super) fn paint(ui: &egui::Ui, center: Pos2, node: &Node) {
    let painter = ui.painter();
    let color = if node.disabled || node.hidden {
        ui.visuals().weak_text_color()
    } else {
        crate::editor::theme::accent(ui)
    };
    let stroke = Stroke::new(1.05, color);
    let point = |x, y| center + vec2(x, y);
    let line = |x1, y1, x2, y2| {
        painter.line_segment([point(x1, y1), point(x2, y2)], stroke);
    };
    let frame = |width, height| {
        painter.rect_stroke(
            Rect::from_center_size(center, vec2(width, height)),
            1.5,
            stroke,
            StrokeKind::Inside,
        );
    };
    match &node.kind {
        Widget::Panel => {
            frame(12.0, 10.0);
            match node.layout.flow {
                Flow::Overlay => {}
                Flow::Row => line(0.0, -4.0, 0.0, 4.0),
                Flow::Column => line(-5.0, 0.0, 5.0, 0.0),
                Flow::Grid => {
                    line(-5.0, 0.0, 5.0, 0.0);
                    line(0.0, -4.0, 0.0, 4.0);
                }
            }
            if node.layout.scroll_y {
                line(3.0, -2.0, 3.0, 2.0);
            }
        }
        Widget::Section { .. } => {
            frame(12.0, 10.0);
            line(-5.0, 0.0, 5.0, 0.0);
            line(-3.0, -3.0, -1.5, -1.5);
            line(-1.5, -1.5, 0.0, -3.0);
        }
        Widget::Label | Widget::ShapedLabel { .. } => {
            line(-4.0, -3.5, 4.0, -3.5);
            line(0.0, -3.5, 0.0, 4.0);
            line(-2.0, 4.0, 2.0, 4.0);
        }
        Widget::Image => {
            frame(12.0, 10.0);
            painter.circle_filled(point(-2.5, -2.0), 0.85, color);
            painter.add(egui::Shape::line(
                vec![point(-5.0, 3.5), point(0.5, -1.0), point(5.0, 3.5)],
                stroke,
            ));
        }
        Widget::TextEntry => {
            frame(12.0, 8.0);
            line(-2.0, -2.0, -2.0, 2.0);
            line(0.0, 1.5, 3.0, 1.5);
        }
        Widget::Button { .. } => {
            frame(12.0, 8.0);
            line(-2.5, 0.0, 2.5, 0.0);
        }
        Widget::Slider { .. } => {
            line(-5.5, 0.0, -1.0, 0.0);
            line(3.0, 0.0, 5.5, 0.0);
            painter.circle_stroke(point(1.0, 0.0), 2.0, stroke);
        }
        Widget::Toggle { .. } => {
            frame(12.0, 7.0);
            painter.circle_filled(point(2.5, 0.0), 1.5, color);
        }
        Widget::ChoiceList { .. } | Widget::ItemList { .. } => {
            for y in [-3.5, 0.0, 3.5] {
                painter.circle_filled(point(-4.5, y), 0.8, color);
                line(-1.5, y, 4.5, y);
            }
        }
        Widget::ProgressBar { .. } => {
            frame(12.0, 6.0);
            painter.rect_filled(
                Rect::from_min_max(point(-4.0, -1.0), point(1.0, 1.0)),
                0.5,
                color,
            );
        }
    }
}
