use eframe::egui;
use zeph_render::{
    CollisionLayer, Project, RuntimeUiMode,
    editing::EditCommand,
    settings::{Capabilities, ResolvedSettings, SettingsLayers, SettingsPatch},
};

use super::Editor;

mod branding;
mod catalog;
mod collision_layers;
mod nvidia;
mod player;
mod save_slots;

const SETTINGS_REQUEST: &str = "open-project-settings-category";

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Category {
    #[default]
    General,
    Imports,
    Branding,
    InputMap,
    CollisionLayers,
    GameVariables,
    SaveSlots,
    GameplayCatalog,
    Player,
    Preview,
    Nvidia,
}

#[derive(Default)]
pub(super) struct ProjectSettings {
    category: Category,
    query: String,
    committed_name: String,
    branding: branding::Panel,
    draft_name: String,
    scene_query: String,
    collision_layers: collision_layers::LayerEditor,
    catalog: catalog::Panel,
    save_slots: save_slots::Panel,
    preview_graphics: SettingsPatch,
    nvidia: nvidia::Setup,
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
        let default_ui = matches_query(
            &query,
            "general project default ui hud inherit runtime user interface",
        );
        let general = name || default_scene || default_ui;
        let imports = matches_query(
            &query,
            "imports assets gltf glb mesh textures encoding compression default rgba8 uastc etc1s balanced auto",
        );
        let branding = matches_query(&query, "branding export window title icon png package");
        let input_map = matches_query(
            &query,
            "input map actions bindings keyboard gamepad rebind restore defaults",
        );
        let collision_layers = matches_query(
            &query,
            "physics collision layers collider membership masks filters sensors triggers",
        );
        let game_variables = matches_query(
            &query,
            "game variables global gameplay session state score inventory",
        );
        let gameplay_catalog = matches_query(
            &query,
            "gameplay catalog items quests dialogue inventory objective speaker",
        );
        let gameplay_saves = matches_query(&query, "game save slots load checkpoint persistence");
        let player = matches_query(
            &query,
            "player display window mode windowed borderless resolution graphics preset highest defaults anti aliasing taa fxaa msaa ambient occlusion ssao fog bloom shadows upscaling dlss fsr reflex frame generation fps vsync frame limit",
        );
        let preview = matches_query(
            &query,
            "viewport preview graphics ambient occlusion ssao fog bloom shadows",
        );
        let nvidia = matches_query(
            &query,
            "nvidia dlss streamline super resolution reflex frame generation d3d12 setup",
        );
        let categories = [
            (Category::General, "General", general),
            (Category::Imports, "Imports", imports),
            (Category::Branding, "Branding", branding),
            (Category::InputMap, "Input Map", input_map),
            (
                Category::CollisionLayers,
                "Collision Layers",
                collision_layers,
            ),
            (Category::Player, "Player", player),
            (Category::GameVariables, "Game Variables", game_variables),
            (Category::SaveSlots, "Save Slots", gameplay_saves),
            (
                Category::GameplayCatalog,
                "Gameplay Catalog",
                gameplay_catalog,
            ),
            (Category::Preview, "Viewport Preview", preview),
            (Category::Nvidia, "NVIDIA DLSS", nvidia),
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
                            let runtime_ui = default_ui
                                .then(|| default_runtime_ui(ui, project))
                                .flatten();
                            title.or(scene).or(runtime_ui)
                        })
                        .inner
                    })
                    .inner;
                if let Some(command) = command
                    && (!matches!(command, EditCommand::SetDefaultRuntimeUi { .. })
                        || self.finish_ui_widget_input(ui.ctx()))
                {
                    self.execute(command);
                }
            }
            Category::Imports => {
                let enabled = editable && !self.assets.is_busy();
                ui.add_enabled_ui(enabled, |ui| self.assets.show_texture_settings(ui));
            }
            Category::InputMap => self.input_panel(ui),
            Category::Branding => {
                if let Some(document) = &self.document
                    && let Some(branding) = ui
                        .add_enabled_ui(editable, |ui| {
                            settings.branding.show(
                                ui,
                                document.path(),
                                document.root(),
                                self.session.project().branding(),
                            )
                        })
                        .inner
                {
                    self.execute(EditCommand::SetProjectBranding { branding });
                }
            }
            Category::GameVariables => {
                egui::ScrollArea::vertical()
                    .id_salt("project-game-variables")
                    .show(ui, |ui| {
                        let key = ui
                            .id()
                            .with(self.document.as_ref().map(super::Document::path));
                        self.gameplay_value_settings(ui, key, true);
                    });
            }
            Category::SaveSlots => {
                let command = egui::ScrollArea::vertical()
                    .id_salt("project-save-slots")
                    .show(ui, |ui| {
                        ui.add_enabled_ui(editable, |ui| {
                            settings.save_slots.show(ui, self.session.project())
                        })
                        .inner
                    })
                    .inner;
                if let Some(command) = command {
                    self.execute(command);
                }
            }
            Category::GameplayCatalog => {
                let committed = self.session.project().gameplay_catalog();
                let command = egui::ScrollArea::vertical()
                    .id_salt("project-gameplay-catalog")
                    .show(ui, |ui| settings.catalog.show(ui, committed, editable))
                    .inner
                    .map(|catalog| EditCommand::SetGameplayCatalog { catalog });
                if let Some(command) = command {
                    let result = self.invoke_action("set_gameplay_catalog", Some(command));
                    match result {
                        Ok(()) => self
                            .project_settings
                            .catalog
                            .reload(self.session.project().gameplay_catalog()),
                        Err(error) => {
                            let message = format!("{error:#}");
                            self.project_settings.catalog.report_error(message.clone());
                            self.error = Some(message);
                        }
                    }
                }
            }
            Category::CollisionLayers => {
                let layers = self.session.project().collision_layers();
                let draft = egui::ScrollArea::vertical()
                    .id_salt("project-collision-layers")
                    .show(ui, |ui| {
                        ui.add_enabled_ui(editable, |ui| settings.collision_layers.show(ui, layers))
                            .inner
                    })
                    .inner;
                if let Some(layers) = draft {
                    self.apply_collision_layers(layers);
                }
            }
            Category::Player => {
                let defaults = *self.session.project().default_settings();
                let draft = egui::ScrollArea::vertical()
                    .id_salt("project-player")
                    .show(ui, |ui| {
                        ui.add_enabled_ui(editable, |ui| player::panel(ui, defaults))
                            .inner
                    })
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
            Category::Nvidia => {
                let project = self.session.project();
                let command = egui::ScrollArea::vertical()
                    .id_salt("project-nvidia")
                    .show(ui, |ui| settings.nvidia.show(ui, project, editable))
                    .inner;
                if let Some(command) = command {
                    self.execute(command);
                }
            }
        }
    }

    pub(super) fn show_project_input_map(&mut self) {
        self.project_settings.query.clear();
        self.project_settings.category = Category::InputMap;
    }

    pub(super) fn show_project_branding(&mut self) {
        self.project_settings.query.clear();
        self.project_settings.category = Category::Branding;
    }

    pub(super) fn collision_layer_settings_link(ui: &mut egui::Ui) {
        project_settings_link(ui, "Collision Layers", Category::CollisionLayers);
    }

    pub(super) fn input_map_link(ui: &mut egui::Ui) {
        project_settings_link(ui, "Input Map", Category::InputMap);
    }

    pub(super) fn take_project_settings_request(&mut self, ctx: &egui::Context) -> bool {
        let Some(category) =
            ctx.data_mut(|data| data.remove_temp::<Category>(egui::Id::new(SETTINGS_REQUEST)))
        else {
            return false;
        };
        self.project_settings.query.clear();
        self.project_settings.category = category;
        true
    }

    fn apply_collision_layers(&mut self, layers: Vec<CollisionLayer>) {
        let retained_ids = self
            .session
            .project()
            .collision_layers()
            .iter()
            .all(|old| layers.iter().any(|layer| layer.id == old.id));
        let previous = self.session.revision();
        self.execute(EditCommand::SetCollisionLayers { layers });
        if retained_ids {
            let revision = self.session.revision();
            self.collider_draft.carry_revision(previous, revision);
            self.character_draft.carry_revision(previous, revision);
        }
    }
}

fn project_settings_link(ui: &mut egui::Ui, title: &str, category: Category) {
    if ui.small_button(title).clicked() {
        ui.ctx()
            .data_mut(|data| data.insert_temp(egui::Id::new(SETTINGS_REQUEST), category));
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
            .on_hover_text(format!("{} ({})", scene.title, scene.id));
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
                let label = format!("{} ({})", scene.title, scene.id);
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

fn default_runtime_ui(ui: &mut egui::Ui, project: &Project) -> Option<EditCommand> {
    let active = project.default_runtime_ui_id();
    let sources = project
        .scenes
        .iter()
        .filter(|scene| scene.runtime_ui_mode() == RuntimeUiMode::Override)
        .filter_map(|scene| Some((scene, scene.runtime_ui_id()?)));
    let has_source = sources.clone().next().is_some();
    let label = ui.label("Default UI");
    let picker = ui
        .add_enabled_ui(has_source || active.is_some(), |ui| {
            egui::ComboBox::from_id_salt("project-default-ui")
                .selected_text(active.map_or("None", zeph_asset::AssetId::as_str))
                .width(ui.available_width().min(300.0))
                .height(224.0)
                .truncate()
                .show_ui(ui, |ui| {
                    if ui.selectable_label(active.is_none(), "None").clicked() {
                        return active
                            .map(|_| EditCommand::SetDefaultRuntimeUi { source_scene: None });
                    }
                    for (scene, document) in sources {
                        let label = format!("{} ({document})", scene.title);
                        if ui
                            .selectable_label(false, &label)
                            .on_hover_text(&scene.id)
                            .clicked()
                        {
                            return Some(EditCommand::SetDefaultRuntimeUi {
                                source_scene: Some(scene.id.clone()),
                            });
                        }
                    }
                    None
                })
        })
        .inner;
    picker.response.labelled_by(label.id);
    if has_source {
        ui.weak(
            "Choose a scene to use its UI, startup page, and game bindings as the project default.",
        );
    } else {
        ui.weak("Attach a local UI document to a scene to make it available here.");
    }
    picker.inner.flatten()
}
