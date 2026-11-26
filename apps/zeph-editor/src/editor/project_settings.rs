use eframe::egui;
use zeph_render::{
    Project,
    editing::EditCommand,
    settings::{Capabilities, ResolvedSettings, SettingsLayers, SettingsPatch},
};

use super::Editor;

mod player;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Category {
    #[default]
    General,
    InputMap,
    Player,
    Preview,
}

#[derive(Default)]
pub(super) struct ProjectSettings {
    category: Category,
    query: String,
    committed_name: String,
    draft_name: String,
    scene_query: String,
    preview_graphics: SettingsPatch,
}

impl Editor {
    pub(super) fn project_settings_panel(&mut self, ui: &mut egui::Ui) {
        let editable = !self.play.active() && !self.session.has_active_transaction();
        let settings = &mut self.project_settings;
        ui.add(
            egui::TextEdit::singleline(&mut settings.query)
                .hint_text("Search project settings")
                .desired_width(ui.available_width())
                .char_limit(128),
        );
        let query = settings.query.to_lowercase();
        let name = matches_query(&query, "general project name title");
        let default_scene = matches_query(&query, "general project default scene startup");
        let general = name || default_scene;
        let input_map = matches_query(
            &query,
            "input map actions bindings keyboard gamepad rebind restore defaults",
        );
        let player = matches_query(
            &query,
            "player display window mode windowed borderless resolution graphics anti aliasing taa fxaa msaa ambient occlusion ssao fog bloom",
        );
        let preview = matches_query(
            &query,
            "viewport preview graphics ambient occlusion ssao fog bloom",
        );
        let categories = [
            (Category::General, "General", general),
            (Category::InputMap, "Input Map", input_map),
            (Category::Player, "Player", player),
            (Category::Preview, "Viewport Preview", preview),
        ];
        let Some((fallback, _, _)) = categories.iter().find(|(_, _, available)| *available) else {
            ui.weak("No matching project settings");
            return;
        };
        let mut category = categories
            .iter()
            .find_map(|&(category, _, available)| {
                (available && category == settings.category).then_some(category)
            })
            .unwrap_or(*fallback);
        ui.horizontal_wrapped(|ui| {
            for (choice, label, available) in categories {
                if available && ui.selectable_value(&mut category, choice, label).clicked() {
                    settings.category = category;
                }
            }
        });
        ui.separator();

        match category {
            Category::General => {
                let project = self.session.project();
                let command = egui::ScrollArea::vertical()
                    .id_salt("project-general")
                    .show(ui, |ui| {
                        ui.add_enabled_ui(editable, |ui| {
                            let title = name
                                .then(|| settings.project_name(ui, &project.title))
                                .flatten()
                                .map(|title| EditCommand::SetProjectTitle { title });
                            let scene = default_scene
                                .then(|| settings.default_scene(ui, project))
                                .flatten()
                                .map(|scene| EditCommand::SetDefaultScene { scene });
                            title.or(scene)
                        })
                        .inner
                    })
                    .inner;
                if let Some(command) = command {
                    self.execute(command);
                }
            }
            Category::InputMap => self.input_panel(ui),
            Category::Player => {
                let defaults = *self.session.project().default_settings();
                let draft = ui
                    .add_enabled_ui(editable, |ui| player::panel(ui, defaults))
                    .inner;
                if draft != defaults {
                    self.execute(EditCommand::SetProjectSettings { settings: draft });
                }
            }
            Category::Preview => {
                let project = self.session.project();
                let capabilities = project
                    .scene_index(Some(&self.selected))
                    .ok()
                    .map(|index| Capabilities::for_scene(&project.scenes[index]))
                    .unwrap_or_default();
                let before = settings.preview_graphics;
                ui.weak("Applies to the editing viewport for this project session.");
                ui.add_enabled_ui(editable, |ui| {
                    player::effects(
                        ui,
                        &mut settings.preview_graphics,
                        SettingsLayers {
                            project: Some(project.default_settings()),
                            ..Default::default()
                        }
                        .effective(),
                        Some(capabilities),
                    );
                    if ui
                        .add_enabled(
                            !settings.preview_graphics.is_empty(),
                            egui::Button::new("Clear preview overrides"),
                        )
                        .clicked()
                    {
                        settings.preview_graphics = SettingsPatch::default();
                    }
                });
                self.preview_pending |= before != settings.preview_graphics;
            }
        }
    }

    pub(super) fn show_project_input_map(&mut self) {
        self.project_settings.query.clear();
        self.project_settings.category = Category::InputMap;
    }
}

impl ProjectSettings {
    pub(super) fn preview_settings(&self, project: &Project) -> ResolvedSettings {
        SettingsLayers {
            project: Some(project.default_settings()),
            preview: Some(&self.preview_graphics),
            ..Default::default()
        }
        .effective()
    }

    fn project_name(&mut self, ui: &mut egui::Ui, committed: &str) -> Option<String> {
        if ui.is_enabled() && self.committed_name != committed {
            committed.clone_into(&mut self.committed_name);
            committed.clone_into(&mut self.draft_name);
        }
        let label = ui.label("Name");
        let mut preview;
        let draft = if ui.is_enabled() {
            &mut self.draft_name
        } else {
            preview = committed.to_owned();
            &mut preview
        };
        let edit = ui
            .add(egui::TextEdit::singleline(draft).desired_width(ui.available_width()))
            .labelled_by(label.id);
        let changed = draft.as_str() != committed && !draft.trim().is_empty();
        let apply = ui
            .add_enabled(changed, egui::Button::new("Apply name"))
            .clicked();
        let enter = edit.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
        (ui.is_enabled() && changed && (apply || enter)).then(|| draft.clone())
    }

    fn default_scene(&mut self, ui: &mut egui::Ui, project: &Project) -> Option<String> {
        let active = project.scene_index(None).ok()?;
        let scene = &project.scenes[active];
        let label = ui.label("Default scene");
        let enabled = ui.is_enabled();
        let picker_id = "project-default-scene";
        let button_id = ui.make_persistent_id(egui::IdSalt::new(picker_id));
        let opening = !egui::ComboBox::is_open(ui.ctx(), button_id);
        let picker = egui::ComboBox::from_id_salt(picker_id)
            .selected_text(scene.title.as_str())
            .width(ui.available_width().min(300.0))
            .height(224.0)
            .truncate()
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show_ui(ui, |ui| {
                if !enabled {
                    ui.close();
                    return None;
                }
                self.choose_scene(ui, project, active, opening)
            });
        picker
            .response
            .labelled_by(label.id)
            .on_hover_text(format!("{} · {}", scene.title, scene.id));
        picker.inner.flatten()
    }

    fn choose_scene(
        &mut self,
        ui: &mut egui::Ui,
        project: &Project,
        active: usize,
        opening: bool,
    ) -> Option<String> {
        if opening {
            self.scene_query.clear();
        }
        let search = ui.add(
            egui::TextEdit::singleline(&mut self.scene_query)
                .hint_text("Search scene titles or IDs")
                .desired_width(ui.available_width())
                .char_limit(128),
        );
        if opening {
            search.request_focus();
        }
        let query = self.scene_query.to_lowercase();
        let matches: Vec<_> = project
            .scenes
            .iter()
            .enumerate()
            .filter(|(_, scene)| {
                query.is_empty()
                    || matches_query(
                        &query,
                        &format!("{} {}", scene.title, scene.id).to_lowercase(),
                    )
            })
            .collect();
        let Some(&first) = matches.first() else {
            ui.weak("No matching scenes");
            return None;
        };
        let mut selection = (search.lost_focus()
            && ui.input(|input| input.key_pressed(egui::Key::Enter)))
        .then_some(first);
        let row_height = ui.spacing().interact_size.y;
        let mut scroll = egui::ScrollArea::vertical()
            .id_salt("default-scene-results")
            .min_scrolled_height(132.0)
            .max_height(160.0);
        if opening || search.changed() {
            scroll = scroll.vertical_scroll_offset(0.0);
        }
        scroll.show_rows(ui, row_height, matches.len(), |ui, rows| {
            for &(index, scene) in &matches[rows] {
                let label = format!("{} · {}", scene.title, scene.id);
                let row = ui.push_id(&scene.id, |ui| {
                    ui.add_sized(
                        [ui.available_width(), row_height],
                        egui::Button::selectable(index == active, &label).truncate(),
                    )
                });
                if row.inner.on_hover_text(label).clicked() {
                    selection = Some((index, scene));
                }
            }
        });
        let (index, scene) = selection?;
        ui.close();
        (index != active).then(|| scene.id.clone())
    }
}

fn matches_query(query: &str, text: &str) -> bool {
    query.split_whitespace().all(|term| text.contains(term))
}
