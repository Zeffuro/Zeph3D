use std::{path::PathBuf, sync::mpsc};

use anyhow::Result;
use eframe::egui;
use serde::{Deserialize, Serialize};

#[cfg(target_os = "macos")]
mod core_text;
#[cfg(windows)]
mod direct_write;
#[cfg(target_os = "linux")]
mod fontconfig;

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
pub(super) struct Face {
    pub family: String,
    pub style: String,
    pub path: PathBuf,
    pub index: u32,
}

impl Face {
    pub fn label(&self) -> String {
        format!("{} / {}", self.family, self.style)
    }
}

#[derive(Default)]
pub(super) struct Picker {
    catalog: Option<Result<Vec<Face>, String>>,
    pending: Option<mpsc::Receiver<Result<Vec<Face>, String>>>,
    search: String,
}

impl Picker {
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        active: Option<&Face>,
        recent: &[Face],
    ) -> Option<Face> {
        if let Some(pending) = &self.pending {
            match pending.try_recv() {
                Ok(result) => {
                    self.catalog = Some(result);
                    self.pending = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.catalog =
                        Some(Err("Font enumeration ended before returning a list.".into()));
                    self.pending = None;
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        if self.catalog.is_none() && self.pending.is_none() {
            let (send, receive) = mpsc::channel();
            let ctx = ui.ctx().clone();
            match std::thread::Builder::new()
                .name("editor-system-fonts".into())
                .spawn(move || {
                    let _ = send.send(enumerate().map_err(|error| format!("{error:#}")));
                    ctx.request_repaint();
                }) {
                Ok(_) => self.pending = Some(receive),
                Err(error) => self.catalog = Some(Err(error.to_string())),
            }
        }
        for face in recent {
            if ui
                .selectable_label(active == Some(face), face.label())
                .clicked()
            {
                return Some(face.clone());
            }
        }
        let Some(result) = &self.catalog else {
            ui.spinner();
            return None;
        };
        let faces = match result {
            Ok(faces) => faces,
            Err(error) => {
                ui.weak(error);
                return None;
            }
        };
        let search = &mut self.search;
        let filter = ui.add(
            egui::TextEdit::singleline(search).hint_text("Filter installed families and styles"),
        );
        ui.ctx().accesskit_node_builder(filter.id, |node| {
            node.set_label("Filter installed fonts");
        });
        let search = search.trim().to_lowercase();
        let filtered: Vec<_> = faces
            .iter()
            .filter(|face| search.is_empty() || face.label().to_lowercase().contains(&search))
            .collect();
        let mut selected = None;
        let height = ui.spacing().interact_size.y;
        egui::ScrollArea::vertical().max_height(240.0).show_rows(
            ui,
            height,
            filtered.len(),
            |ui, rows| {
                for index in rows {
                    let face = filtered[index];
                    if ui
                        .selectable_label(active == Some(face), face.label())
                        .clicked()
                    {
                        selected = Some(face.clone());
                    }
                }
            },
        );
        selected
    }
}

fn enumerate() -> Result<Vec<Face>> {
    #[cfg(windows)]
    let mut faces = direct_write::enumerate()?;
    #[cfg(target_os = "linux")]
    let mut faces = fontconfig::enumerate()?;
    #[cfg(target_os = "macos")]
    let mut faces = core_text::enumerate()?;
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    let mut faces: Vec<Face> = Vec::new();
    faces.sort_unstable();
    faces.dedup();
    Ok(faces)
}

fn supported(path: &std::path::Path) -> bool {
    path.is_absolute()
        && path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| {
                ["ttf", "otf", "ttc", "otc"]
                    .iter()
                    .any(|allowed| ext.eq_ignore_ascii_case(allowed))
            })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installed_font_filter_keeps_its_accessible_name_with_text() {
        let context = egui::Context::default();
        context.enable_accesskit();
        let mut picker = Picker {
            catalog: Some(Ok(Vec::new())),
            ..Default::default()
        };
        for search in ["", "georgia"] {
            picker.search = search.into();
            let output = context.run_ui(Default::default(), |ui| {
                picker.show(ui, None, &[]);
            });
            let tree = output.platform_output.accesskit_update.unwrap();
            let filter = tree
                .nodes
                .iter()
                .map(|(_, node)| node)
                .find(|node| node.role() == egui::accesskit::Role::TextInput)
                .expect("installed font filter");
            assert_eq!(filter.label(), Some("Filter installed fonts"));
            assert_eq!(filter.value(), Some(search));
        }
    }

    #[test]
    #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
    fn installed_fonts_come_from_native_catalog_and_load_as_editor_faces() -> Result<()> {
        let faces = enumerate()?;
        assert!(
            faces
                .iter()
                .any(|face| { super::super::load_indexed_font(&face.path, face.index).is_ok() })
        );
        assert!(faces.windows(2).all(|pair| pair[0] < pair[1]));
        Ok(())
    }
}
