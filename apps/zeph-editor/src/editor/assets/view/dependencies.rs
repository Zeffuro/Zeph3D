use std::path::Path;

use eframe::egui;

use super::{AssetBrowser, DependencyState, path_label};
use crate::editor::assets::MAX_DETAIL;

pub(super) fn show(ui: &mut egui::Ui, browser: &AssetBrowser, number: usize) -> Option<usize> {
    let mut rows: Vec<_> = browser.index.dependency_rows(number).collect();
    if rows.is_empty() {
        return None;
    }
    rows.sort_by_key(|row| (!row.detail.state.needs_attention(), row.role));
    let attention = rows
        .iter()
        .take_while(|row| row.detail.state.needs_attention())
        .count();
    ui.separator();
    ui.horizontal(|ui| {
        ui.strong("Dependencies");
        if attention == 0 {
            ui.weak("All current");
        } else {
            ui.colored_label(
                ui.visuals().warn_fg_color,
                format!("{attention} need attention"),
            );
        }
    });

    egui::ScrollArea::vertical()
        .id_salt(("asset-dependency-list", &browser.index.files[number].path))
        .max_height(170.0)
        .show(ui, |ui| {
            let mut selected = None;
            for row in rows.iter().take(MAX_DETAIL) {
                if row.detail.state == DependencyState::Snapshot {
                    let role = row.detail.id.as_str().rsplit('/').next().unwrap();
                    ui.label(format!("{} ({role})", row.detail.state.label()));
                    continue;
                }
                if row.detail.state == DependencyState::Bundled {
                    ui.label(row.detail.state.label());
                    continue;
                }
                ui.horizontal_wrapped(|ui| {
                    ui.strong(row.role.label());
                    if row.detail.state != DependencyState::Current {
                        ui.colored_label(ui.visuals().warn_fg_color, row.detail.state.label())
                            .on_hover_text(explanation(row.detail.state, row.detail.source));
                    }
                });
                if let Some(path) = row.detail.path.as_deref() {
                    if reveal_file(ui, path, row.target.is_some()) {
                        selected = row.target;
                    }
                } else {
                    ui.weak("Path unavailable")
                        .on_hover_text(row.detail.id.as_str());
                }
                ui.add_space(3.0);
            }
            if rows.len() > MAX_DETAIL {
                ui.weak(format!("{} more dependencies", rows.len() - MAX_DETAIL));
            }
            selected
        })
        .inner
}

fn reveal_file(ui: &mut egui::Ui, path: &Path, available: bool) -> bool {
    let label = path_label(path.file_name().map(Path::new).unwrap_or(path));
    let full_path = path_label(path);
    ui.scope(|ui| {
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
        if available {
            ui.link(label)
                .on_hover_text(format!("Reveal {full_path}"))
                .clicked()
        } else {
            ui.weak(label).on_hover_text(full_path);
            false
        }
    })
    .inner
}

fn explanation(state: DependencyState, source: bool) -> &'static str {
    match state {
        DependencyState::Current | DependencyState::Bundled | DependencyState::Snapshot => "",
        DependencyState::Missing => "This file could not be found.",
        DependencyState::Changed if source => {
            "This source differs from the version used to cook the asset."
        }
        DependencyState::Changed => {
            "This cooked file differs from the version recorded by the asset."
        }
        DependencyState::Invalid => "This file cannot be used for this dependency.",
        DependencyState::Ambiguous => "More than one file matches this dependency.",
    }
}
