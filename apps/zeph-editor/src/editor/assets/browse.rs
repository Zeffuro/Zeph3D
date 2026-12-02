use std::path::PathBuf;

use anyhow::Result;
use eframe::egui;

use super::{AssetBrowser, BrowserKind, index::IndexedFile};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Area {
    Assets,
    Sources,
    Files,
}

impl Area {
    fn for_file(file: &IndexedFile) -> Self {
        if file.source {
            Self::Sources
        } else {
            Self::Assets
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Assets => "Assets",
            Self::Sources => "Sources",
            Self::Files => "Files",
        }
    }
}

impl AssetBrowser {
    pub(in crate::editor) fn show_texture_import(&mut self) {
        self.area = Area::Assets;
        self.folder.clear();
        self.query.clear();
        self.kind = Some(BrowserKind::Texture);
        self.details_open = false;
        self.rebuild_visible();
    }

    pub(in crate::editor) fn review_sources_from_workflow(&mut self) -> Result<()> {
        self.start_reimport_review()?;
        if self.area != Area::Sources {
            self.area = Area::Sources;
            self.folder.clear();
            self.query.clear();
            self.kind = None;
            self.rebuild_visible();
            self.scroll_to_selection = true;
        }
        if let Some(number) = self
            .selected_index()
            .filter(|&row| self.index.files[row].source)
        {
            self.reveal_selected_row(number);
            self.details_open = true;
        } else {
            self.details_open = false;
        }
        Ok(())
    }

    pub(super) fn show_areas(&mut self, ui: &mut egui::Ui) {
        let mut area = self.area;
        ui.horizontal_wrapped(|ui| {
            for (choice, help) in [
                (
                    Area::Assets,
                    "Project assets available for use in scenes and scripts",
                ),
                (
                    Area::Sources,
                    "Original files and dependencies under source/",
                ),
                (Area::Files, "Browse the project folder"),
            ] {
                ui.selectable_value(&mut area, choice, choice.label())
                    .on_hover_text(help);
            }
        });
        if area != self.area {
            self.change_area(area);
            self.details_open = false;
        }
    }

    pub(super) fn change_area(&mut self, area: Area) {
        if area != self.area {
            self.area = area;
            self.folder.clear();
            self.rebuild_displayed();
            self.scroll_to_selection = true;
        }
    }

    pub(super) fn reveal_row(&mut self, number: usize) {
        let path = self.index.files[number].path.clone();
        match self.select(Some(path)) {
            Ok(()) => self.reveal_selected_row(number),
            Err(error) => self.failure(error),
        }
    }

    pub(super) fn reveal_selected_row(&mut self, number: usize) {
        self.change_area(Area::for_file(&self.index.files[number]));
        if self.is_generated_texture(number) {
            self.set_generated_textures(true);
        }
        if !self.displayed().contains(&number) {
            self.query.clear();
            self.kind = None;
            self.folder.clear();
            self.rebuild_visible();
        }
        self.move_form = None;
        self.scroll_to_selection = true;
    }

    pub(super) fn rebuild_displayed(&mut self) {
        self.visible_in_area.clear();
        self.generated_texture_count = 0;
        let folder = PathBuf::from(self.folder.trim().replace('\\', "/"));
        for &number in &self.visible {
            let file = &self.index.files[number];
            if self.area != Area::for_file(file)
                || !folder.as_os_str().is_empty()
                    && !file
                        .path
                        .parent()
                        .is_some_and(|parent| parent.starts_with(&folder))
            {
                continue;
            }
            if self.is_generated_texture(number) {
                self.generated_texture_count += 1;
                if !self.show_generated_textures {
                    continue;
                }
            }
            self.visible_in_area.push(number);
        }
    }

    fn is_generated_texture(&self, number: usize) -> bool {
        let file = &self.index.files[number];
        !file.source
            && file.kind == super::BrowserKind::Texture
            && self.index.problems[number] == 0
            && file
                .id
                .as_ref()
                .is_some_and(zeph_asset::is_shared_gltf_texture_id)
    }

    pub(super) fn set_generated_textures(&mut self, show: bool) {
        if self.show_generated_textures != show {
            self.show_generated_textures = show;
            self.rebuild_displayed();
            self.scroll_to_selection = true;
        }
    }

    pub(super) fn displayed(&self) -> &[usize] {
        &self.visible_in_area
    }

    pub(super) fn displayed_selection(&self) -> Option<usize> {
        self.selected_index()
            .filter(|number| self.displayed().binary_search(number).is_ok())
    }

    pub(super) fn take_selection_scroll(&mut self) -> Option<usize> {
        if !std::mem::take(&mut self.scroll_to_selection) {
            return None;
        }
        let selected = self.selected_index()?;
        self.displayed()
            .iter()
            .position(|&number| number == selected)
    }
}
