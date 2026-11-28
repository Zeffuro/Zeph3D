use std::{path::PathBuf, time::Duration};

use eframe::egui;

use super::super::AssetBrowser;

impl AssetBrowser {
    pub(in crate::editor::assets) fn show_file_drop(&mut self, ui: &mut egui::Ui) {
        let rect = ui.max_rect().intersect(ui.clip_rect());
        let Some(target) = file_drop_target(ui, rect) else {
            return;
        };
        if target.released {
            let paths = target.take_paths(ui.ctx());
            let cooker = self.form.cooker_path();
            if let Err(error) = self.start_intake(paths, cooker) {
                self.failure(error);
            }
            ui.ctx().request_repaint();
        } else {
            let busy = self.is_busy();
            let color = if busy {
                ui.visuals().warn_fg_color
            } else {
                ui.visuals().selection.stroke.color
            };
            ui.painter().rect_stroke(
                rect.shrink(1.0),
                3.0,
                egui::Stroke::new(2.0, color),
                egui::StrokeKind::Inside,
            );
            ui.colored_label(
                color,
                if busy {
                    "Wait for the current asset job"
                } else {
                    "Release to import files"
                },
            );
        }
    }
}

pub(in crate::editor) struct FileDropTarget {
    pub point: egui::Pos2,
    pub released: bool,
}

impl FileDropTarget {
    pub(in crate::editor) fn take_paths(&self, ctx: &egui::Context) -> Vec<PathBuf> {
        if !self.released {
            return Vec::new();
        }
        ctx.input_mut(|input| std::mem::take(&mut input.raw.dropped_files))
            .into_iter()
            .filter_map(|file| file.path)
            .collect()
    }
}

pub(in crate::editor) fn file_drop_target(
    ui: &egui::Ui,
    rect: egui::Rect,
) -> Option<FileDropTarget> {
    let (hovering, released) = ui.input(|input| {
        (
            !input.raw.hovered_files.is_empty(),
            !input.raw.dropped_files.is_empty(),
        )
    });
    if !ui.is_enabled() || (!hovering && !released) {
        return None;
    }
    if hovering {
        ui.ctx().request_repaint_after(Duration::from_millis(32));
    }
    let point = drop_position(ui)?;
    let layer = ui.layer_id();
    (rect.intersect(ui.clip_rect()).contains(point)
        && ui.ctx().layer_id_at(point) == Some(layer)
        && ui.ctx().memory(|memory| memory.is_above_modal_layer(layer)))
    .then_some(FileDropTarget { point, released })
}

fn drop_position(ui: &egui::Ui) -> Option<egui::Pos2> {
    #[cfg(windows)]
    if let Some(window) = ui.input(|input| input.viewport().inner_rect) {
        use windows_sys::Win32::{Foundation::POINT, UI::WindowsAndMessaging::GetCursorPos};

        // Winit's OLE drop events carry filenames without the pointer position.
        let mut cursor = POINT::default();
        if unsafe { GetCursorPos(&mut cursor) } == 0 {
            return None;
        }
        let screen = egui::pos2(cursor.x as f32, cursor.y as f32) / ui.ctx().pixels_per_point();
        return Some((screen - window.min).to_pos2());
    }
    ui.input(|input| input.pointer.latest_pos())
}
