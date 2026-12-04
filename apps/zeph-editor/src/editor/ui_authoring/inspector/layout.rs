use eframe::egui;
use zeph_ui::{Anchor, Flow, Layout, Widget};

use crate::editor::{
    theme,
    workbench_inspector::{matches_property_filter, property_row, property_section},
};

use super::{Sections, WidgetInputs};

#[cfg(test)]
mod tests;

const TITLE: &str = "Layout";

#[derive(Default)]
struct LayoutRows<'a> {
    filter: &'a str,
    matched: bool,
}

impl LayoutRows<'_> {
    fn show(
        &mut self,
        ui: &mut egui::Ui,
        label: &str,
        aliases: &[&str],
        contents: impl FnOnce(&mut egui::Ui, egui::Id),
    ) {
        if !self.filter.split_whitespace().all(|word| {
            matches_property_filter(word, &[TITLE, label]) || matches_property_filter(word, aliases)
        }) {
            return;
        }
        if !self.matched && !self.filter.is_empty() {
            ui.strong(TITLE);
        }
        self.matched = true;
        property_row(ui, label, contents);
    }
}

pub(super) fn show(
    ui: &mut egui::Ui,
    sections: &mut Sections<'_>,
    layout: &mut zeph_ui::Layout,
    kind: &Widget,
    inputs: &mut WidgetInputs<'_>,
) {
    let mut rows = LayoutRows {
        filter: sections.filter,
        matched: false,
    };
    if sections.searching() {
        ui.push_id(("property-result", TITLE), |ui| {
            controls(ui, layout, kind, inputs, &mut rows);
        });
        sections.matched |= rows.matched;
    } else {
        sections.matched = true;
        property_section(ui, TITLE, true, false, |ui| {
            controls(ui, layout, kind, inputs, &mut rows);
        });
    }
}

fn controls(
    ui: &mut egui::Ui,
    layout: &mut zeph_ui::Layout,
    kind: &Widget,
    inputs: &mut WidgetInputs<'_>,
    rows: &mut LayoutRows<'_>,
) {
    let section = matches!(kind, Widget::Section { .. });
    rows.show(ui, "Child layout", &[], |ui, row| {
        if section {
            ui.label("Column");
            return;
        }
        egui::ComboBox::from_id_salt("ui-layout-flow")
            .selected_text(format!("{:?}", layout.flow))
            .show_ui(ui, |ui| {
                for (flow, label) in [
                    (Flow::Overlay, "Overlay"),
                    (Flow::Row, "Row"),
                    (Flow::Column, "Column"),
                    (Flow::Grid, "Grid"),
                ] {
                    ui.selectable_value(&mut layout.flow, flow, label);
                }
            })
            .response
            .labelled_by(row);
    });
    let grid = !section && layout.flow == Flow::Grid;
    if grid {
        grid_columns(ui, layout, inputs, rows);
    }
    for (index, label) in ["Horizontal anchor", "Vertical anchor"]
        .into_iter()
        .enumerate()
    {
        rows.show(ui, label, &[], |ui, row| {
            egui::ComboBox::from_id_salt(("ui-anchor", index))
                .selected_text(format!("{:?}", layout.anchor[index]))
                .show_ui(ui, |ui| {
                    for (anchor, label) in [
                        (Anchor::Start, "Start"),
                        (Anchor::Center, "Center"),
                        (Anchor::End, "End"),
                        (Anchor::Stretch, "Stretch"),
                    ] {
                        if section && index == 1 && anchor == Anchor::Stretch {
                            continue;
                        }
                        ui.selectable_value(&mut layout.anchor[index], anchor, label);
                    }
                })
                .response
                .labelled_by(row);
        });
    }
    size_and_offset_rows(ui, layout, section, inputs, rows);
    rows.show(
        ui,
        if section {
            "Min. expanded size"
        } else {
            "Minimum size"
        },
        if section {
            &[
                "minimum expanded size",
                "min expanded size",
                "width",
                "height",
            ]
        } else {
            &["width", "height"]
        },
        |ui, _| {
            dimensions(ui, &mut layout.min_size, inputs);
        },
    );
    optional_size(
        ui,
        rows,
        "Limit max size",
        &["maximum size", "width", "height"],
        &mut layout.max_size,
        [960.0, 600.0],
        inputs,
    );
    let gap_label = if grid { "Shared gap" } else { "Gap" };
    let gap_aliases: &[_] = if grid { &["grid", "spacing"] } else { &[] };
    rows.show(ui, gap_label, gap_aliases, |ui, _| {
        inputs.number(
            ui,
            egui::DragValue::new(&mut layout.gap).range(0.0..=16384.0),
        );
    });
    if grid {
        grid_gap(
            ui,
            rows,
            "Column gap",
            &mut layout.column_gap,
            layout.gap,
            inputs,
        );
        grid_gap(ui, rows, "Row gap", &mut layout.row_gap, layout.gap, inputs);
    }
    for (label, value) in [
        "Left padding",
        "Top padding",
        "Right padding",
        "Bottom padding",
    ]
    .into_iter()
    .zip(&mut layout.padding)
    {
        rows.show(ui, label, &[], |ui, _| {
            inputs.number(ui, egui::DragValue::new(value).range(0.0..=16384.0));
        });
    }
    if !section {
        rows.show(ui, "Clip children", &[], |ui, row| {
            ui.checkbox(&mut layout.clip, "").labelled_by(row);
        });
    }
    if *kind == Widget::Panel && layout.flow == Flow::Column {
        rows.show(ui, "Scroll vertically", &[], |ui, row| {
            ui.checkbox(&mut layout.scroll_y, "").labelled_by(row);
        });
    } else if rows.matched {
        layout.scroll_y = false;
    }
}

fn grid_columns(
    ui: &mut egui::Ui,
    layout: &mut zeph_ui::Layout,
    inputs: &mut WidgetInputs<'_>,
    rows: &mut LayoutRows<'_>,
) {
    rows.show(
        ui,
        "Column sizing",
        &["grid", "fixed", "responsive"],
        |ui, row| {
            let mut responsive = layout.min_cell_width.is_some();
            let mode = if responsive { "Responsive" } else { "Fixed" };
            egui::ComboBox::from_id_salt("grid-column-sizing")
                .selected_text(mode)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut responsive, false, "Fixed");
                    ui.selectable_value(&mut responsive, true, "Responsive");
                })
                .response
                .labelled_by(row)
                .on_hover_text("Responsive grids fit columns to the available width.");
            if responsive != layout.min_cell_width.is_some() {
                layout.min_cell_width = responsive.then_some(160.0);
            }
        },
    );
    if let Some(width) = &mut layout.min_cell_width {
        rows.show(
            ui,
            "Minimum cell width",
            &["responsive", "columns"],
            |ui, _| {
                inputs.number(ui, egui::DragValue::new(width).range(1.0..=16384.0));
            },
        );
    } else {
        rows.show(ui, "Columns", &[], |ui, _| {
            inputs.number(
                ui,
                egui::DragValue::new(&mut layout.columns).range(1..=Layout::MAX_GRID_COLUMNS),
            );
        });
    }
}

fn grid_gap(
    ui: &mut egui::Ui,
    rows: &mut LayoutRows<'_>,
    label: &str,
    gap: &mut Option<f32>,
    inherited: f32,
    inputs: &mut WidgetInputs<'_>,
) {
    rows.show(ui, label, &["grid", "spacing"], |ui, _| {
        ui.horizontal(|ui| {
            let current = gap.unwrap_or(inherited);
            let mut value = current;
            inputs.number(ui, egui::DragValue::new(&mut value).range(-0.0..=16384.0));
            if value.to_bits() != current.to_bits() {
                *gap = (value.to_bits() != inherited.to_bits()).then_some(value);
            }
            if gap.is_some()
                && ui
                    .small_button("Reset")
                    .on_hover_text("Use the shared gap value")
                    .clicked()
            {
                *gap = None;
            }
        });
    });
}

pub(super) fn size_and_offset(
    ui: &mut egui::Ui,
    layout: &mut zeph_ui::Layout,
    section: bool,
    inputs: &mut WidgetInputs<'_>,
) {
    size_and_offset_rows(ui, layout, section, inputs, &mut LayoutRows::default());
}

fn size_and_offset_rows(
    ui: &mut egui::Ui,
    layout: &mut zeph_ui::Layout,
    section: bool,
    inputs: &mut WidgetInputs<'_>,
    rows: &mut LayoutRows<'_>,
) {
    optional_size(
        ui,
        rows,
        if section {
            "Use preferred expanded size"
        } else {
            "Use fixed size"
        },
        &["width", "height"],
        &mut layout.size,
        [160.0, 36.0],
        inputs,
    );
    rows.show(ui, "Anchor offset", &[], |ui, _| {
        ui.horizontal_wrapped(|ui| {
            for (axis, value) in ["X", "Y"].into_iter().zip(&mut layout.offset) {
                ui.label(theme::axis_text(ui, axis));
                inputs.number(
                    ui,
                    egui::DragValue::new(value)
                        .range(-zeph_ui::Layout::MAX_OFFSET..=zeph_ui::Layout::MAX_OFFSET),
                );
            }
        });
    });
}

fn optional_size(
    ui: &mut egui::Ui,
    rows: &mut LayoutRows<'_>,
    label: &str,
    aliases: &[&str],
    size: &mut Option<[f32; 2]>,
    fallback: [f32; 2],
    inputs: &mut WidgetInputs<'_>,
) {
    rows.show(ui, label, aliases, |ui, row| {
        let mut active = size.is_some();
        if ui.checkbox(&mut active, "").labelled_by(row).changed() {
            *size = active.then_some(fallback);
        }
        if let Some(size) = size {
            dimensions(ui, size, inputs);
        }
    });
}

fn dimensions(ui: &mut egui::Ui, size: &mut [f32; 2], inputs: &mut WidgetInputs<'_>) {
    ui.horizontal_wrapped(|ui| {
        for (axis, value) in ["W", "H"].into_iter().zip(size) {
            ui.label(axis);
            inputs.number(ui, egui::DragValue::new(value).range(0.0..=16384.0));
        }
    });
}
