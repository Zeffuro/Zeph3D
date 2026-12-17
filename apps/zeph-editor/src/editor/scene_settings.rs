use eframe::egui::{self, RichText};
use zeph_render::editing::{CameraProjection, EditCommand};

use super::{Editor, theme};

mod gameplay_actions;
mod world_selection;

#[cfg(test)]
mod tests;

const GAMEPLAY_SECTION: &str = "Gameplay variables";

impl Editor {
    pub(super) fn scene_properties(&mut self, ui: &mut egui::Ui) {
        self.show_scene_properties(ui, false);
    }

    pub(super) fn focus_gameplay_variables(&self, ctx: &egui::Context) {
        ctx.data_mut(|data| data.insert_temp(self.gameplay_reveal_id(), true));
        ctx.request_repaint();
    }

    pub(super) fn scene_settings_contents(&mut self, ui: &mut egui::Ui) {
        let reveal = ui.data_mut(|data| data.remove_temp::<bool>(self.gameplay_reveal_id()));
        self.show_scene_properties(ui, reveal.unwrap_or(false));
    }

    fn gameplay_reveal_id(&self) -> egui::Id {
        egui::Id::new((
            "reveal-gameplay-integers",
            self.document.as_ref().map(super::Document::path),
            &self.selected,
        ))
    }

    fn show_scene_properties(&mut self, ui: &mut egui::Ui, reveal_gameplay: bool) {
        let Ok(scene) = self.session.inspect_scene(&self.selected) else {
            return;
        };
        let title_changed = self.title != scene.scene.title;
        let background = scene.background();
        let projection = scene.camera_projection();
        let has_hdr = scene.scene.supports_scene_hdr();
        let has_lighting = scene.scene.local_lights().is_some();
        let has_materials = scene.scene.visibility_materials().is_some()
            || self.alpha_to_coverage().is_some()
            || self.material_anisotropy().is_some();
        let has_sprites = scene.scene.hybrid_sprites().is_some();
        let has_animation = scene.scene.animation_playback().is_some();
        let has_hinges = scene.scene.physics_hinges().is_some();
        let has_constraints = scene.scene.physics_constraints().is_some();
        let entities = scene.scene.entities();
        let script_pointer = entities.map(|scene| scene.script_visual_pointer_events);
        let world_selection = entities.map(|scene| scene.world_selection);
        let has_gameplay_actions = entities.is_some() && scene.scene.runtime_ui_id().is_some();
        let has_terrain = entities.is_some();
        let has_character = entities.is_some_and(|scene| scene.character.is_some());
        let has_duel = entities.is_some_and(|scene| scene.duel.is_some());
        let has_navigation = entities.is_some_and(|scene| {
            scene.navigation.is_some()
                || (!has_character && !has_duel && !scene.entities.is_empty())
        });
        let gameplay_keywords = entities.map(|scene| {
            let mut keywords = String::from(
                "variables integer toggle text state hud script score pickup initial default value",
            );
            for name in scene.gameplay_values.keys() {
                keywords.push(' ');
                keywords.push_str(name);
            }
            keywords
        });
        let project = self.session.project();
        let is_default = project
            .scene_index(None)
            .is_ok_and(|index| project.scenes[index].id == self.selected);

        let id = ui.id().with("scene-settings-search");
        let mut query = ui.data_mut(|data| data.get_temp::<String>(id).unwrap_or_default());
        if reveal_gameplay {
            query = GAMEPLAY_SECTION.to_lowercase();
            ui.data_mut(|data| data.insert_temp(id, query.clone()));
            ui.scroll_to_cursor(Some(egui::Align::TOP));
        }
        if ui
            .add(
                egui::TextEdit::singleline(&mut query)
                    .id(id)
                    .hint_text("Search scene settings")
                    .desired_width(f32::INFINITY),
            )
            .changed()
        {
            ui.data_mut(|data| data.insert_temp(id, query.clone()));
        }
        let query = query.trim().to_lowercase();
        let mut filter = SettingsFilter {
            query: &query,
            shown: false,
        };

        ui.add_space(4.0);
        filter.section(
            ui,
            "General",
            "scene title name id startup projection camera default",
            true,
            |ui| {
                ui.add(
                    egui::Label::new(
                        RichText::new(&self.selected)
                            .monospace()
                            .color(theme::accent(ui)),
                    )
                    .truncate(),
                )
                .on_hover_text(&self.selected);
                self.general_scene_settings(ui, title_changed, projection, is_default);
            },
        );
        if has_terrain {
            filter.section(
                ui,
                "Runtime UI",
                "hud ui document project default inherit override no ui",
                true,
                |ui| self.scene_ui_settings(ui),
            );
        }
        let environment_terms = if has_hdr {
            "skybox sky image hdr linear rgb clear color exposure sun intensity direction light sky fill day night azimuth elevation shadows quality"
        } else {
            "linear rgb clear color"
        };
        filter.section(
            ui,
            "Environment and background",
            environment_terms,
            true,
            |ui| {
                self.scene_hdr_settings(ui);
                self.scene_clear_color(ui, background);
            },
        );
        if has_lighting {
            filter.section(
                ui,
                "Lighting and shadows",
                "local light point spot directional shadow cascade",
                false,
                |ui| {
                    self.local_light_settings(ui);
                    self.shadow_cascade_settings(ui);
                },
            );
            filter.post_processing(ui, self);
        }
        if has_materials {
            filter.section(
                ui,
                "Materials",
                "cooked material anisotropy sampling transparency alpha coverage",
                false,
                |ui| {
                    self.scene_materials(ui);
                },
            );
        }
        if has_sprites {
            filter.section(ui, "Sprites", "sprite billboard texture", false, |ui| {
                self.scene_sprites(ui);
            });
        }
        filter.group(
            ui,
            "World and gameplay",
            &[
                (
                    has_terrain,
                    "terrain brush sculpt heightmap",
                    Editor::terrain_settings,
                ),
                (
                    has_character,
                    "character motor movement input rig player",
                    Editor::character_settings,
                ),
                (
                    has_navigation,
                    "navigation board pathfinding",
                    Editor::board_settings,
                ),
                (
                    has_duel,
                    "duel frame data hurtbox hitbox strike",
                    Editor::duel_settings,
                ),
                (
                    has_animation,
                    "animation clip playback speed",
                    Editor::animation_settings,
                ),
                (
                    has_animation && self.animation_markers().is_some(),
                    "animation marker events",
                    Editor::animation_marker_settings,
                ),
            ],
            self,
        );
        if let Some(keywords) = gameplay_keywords.as_deref() {
            let drafts = ui.make_persistent_id((
                "gameplay-variable-drafts",
                self.document.as_ref().map(super::Document::path),
                &self.selected,
            ));
            filter.section(ui, GAMEPLAY_SECTION, keywords, false, |ui| {
                self.gameplay_value_settings(ui, drafts, false);
            });
        }
        if let Some(mut enabled) = script_pointer {
            filter.section(ui, "Script input", "pointer hover mouse enter exit gameplay events", false, |ui| {
                if ui.checkbox(&mut enabled, "Visual pointer events")
                    .on_hover_text("Send scripts an event when the pointer enters or leaves the foremost visible entity.")
                    .changed()
                {
                    self.execute(EditCommand::SetScriptVisualPointerEvents { scene: self.selected.clone(), enabled });
                }
            });
        }
        if let Some(settings) = world_selection {
            filter.section(
                ui,
                "World Selection",
                "world selectable focus keyboard controller gamepad next previous activate",
                false,
                |ui| self.world_selection_settings(ui, settings),
            );
        }
        if has_gameplay_actions {
            let key = ui.make_persistent_id((
                "gameplay-button-action-draft",
                self.document.as_ref().map(super::Document::path),
                &self.selected,
            ));
            filter.section(
                ui,
                "Gameplay button actions",
                "ui events signal button variable",
                false,
                |ui| {
                    self.gameplay_actions_settings(ui, key);
                },
            );
        }
        filter.group(
            ui,
            "Physics",
            &[
                (
                    has_hinges,
                    "physics collider layers masks contacts collision",
                    Editor::physics_collider_settings,
                ),
                (
                    has_hinges,
                    "physics hinges angular joints",
                    Editor::physics_hinge_settings,
                ),
                (
                    has_constraints,
                    "physics fixed slider joints constraint",
                    Editor::physics_constraint_settings,
                ),
            ],
            self,
        );
        if !filter.shown {
            ui.weak("No matching scene settings");
        }
    }

    fn scene_materials(&mut self, ui: &mut egui::Ui) {
        if let Some(mut cooked_materials) = self.visibility_materials()
            && ui
                .add_enabled(
                    !self.play.active()
                        && !self.session.has_active_transaction()
                        && self.hdr().is_none(),
                    egui::Checkbox::new(&mut cooked_materials, "Use cooked materials"),
                )
                .on_disabled_hover_text("Disable HDR lighting to change material mode.")
                .changed()
        {
            self.execute(EditCommand::SetVisibilityMaterials {
                scene: self.selected.clone(),
                cooked_materials,
            });
        }
        self.scene_transparency_settings(ui);
        self.scene_alpha_to_coverage(ui);
        self.scene_material_sampling(ui);
    }

    fn general_scene_settings(
        &mut self,
        ui: &mut egui::Ui,
        title_changed: bool,
        projection: Option<CameraProjection>,
        is_default: bool,
    ) {
        ui.label("Scene title");
        ui.add(egui::TextEdit::singleline(&mut self.title).desired_width(f32::INFINITY));
        if ui
            .add_enabled(title_changed, egui::Button::new("Apply title"))
            .clicked()
        {
            self.execute(EditCommand::SetSceneTitle {
                scene: self.selected.clone(),
                title: self.title.clone(),
            });
        }
        if let Some(projection) = projection {
            ui.add_space(4.0);
            ui.label("Startup camera projection")
                .on_hover_text("Projection used when the scene starts. The editor viewport has its own camera controls.");
            let mut selected = projection;
            egui::ComboBox::from_id_salt("projection")
                .selected_text(projection_name(selected))
                .show_ui(ui, |ui| {
                    for option in [
                        CameraProjection::Perspective,
                        CameraProjection::Isometric,
                        CameraProjection::Orthographic,
                    ] {
                        ui.selectable_value(&mut selected, option, projection_name(option));
                    }
                });
            if selected != projection {
                self.execute(EditCommand::SetSceneProjection {
                    scene: self.selected.clone(),
                    projection: selected,
                });
            }
        }
        ui.add_space(4.0);
        let default_label = if is_default {
            "Default scene"
        } else {
            "Set as default scene"
        };
        if ui
            .add_enabled(!is_default, egui::Button::new(default_label))
            .clicked()
        {
            self.execute(EditCommand::SetDefaultScene {
                scene: self.selected.clone(),
            });
        }
    }

    fn scene_clear_color(&mut self, ui: &mut egui::Ui, authored: [f32; 3]) {
        let picked = ui
            .horizontal(|ui| {
                ui.label("Clear color").on_hover_text(
                    "Shown behind the scene when the view has no environment image.",
                );
                ui.push_id(&self.selected, |ui| super::color::pick(ui, authored))
                    .inner
            })
            .inner;
        if let Some(color) = picked {
            self.execute(EditCommand::SetSceneBackground {
                scene: self.selected.clone(),
                color,
            });
        }
    }
}

fn projection_name(projection: CameraProjection) -> &'static str {
    match projection {
        CameraProjection::Perspective => "Perspective",
        CameraProjection::Isometric => "Isometric",
        CameraProjection::Orthographic => "Orthographic XY",
    }
}

type Setting = fn(&mut Editor, &mut egui::Ui);

struct SettingsFilter<'a> {
    query: &'a str,
    shown: bool,
}

impl SettingsFilter<'_> {
    fn section(
        &mut self,
        ui: &mut egui::Ui,
        label: &str,
        keywords: &str,
        default_open: bool,
        body: impl FnOnce(&mut egui::Ui),
    ) {
        if matches(self.query, &label.to_lowercase(), keywords) {
            self.show(ui, label, default_open, body);
        }
    }

    fn show(
        &mut self,
        ui: &mut egui::Ui,
        label: &str,
        default_open: bool,
        body: impl FnOnce(&mut egui::Ui),
    ) {
        self.shown = true;
        super::workbench_inspector::property_section(
            ui,
            label,
            default_open,
            !self.query.is_empty(),
            body,
        );
    }

    fn group(
        &mut self,
        ui: &mut egui::Ui,
        label: &str,
        settings: &[(bool, &str, Setting)],
        editor: &mut Editor,
    ) {
        let query = self.query;
        let normalized = label.to_lowercase();
        let mut matching = settings
            .iter()
            .filter(|(available, keywords, _)| *available && matches(query, &normalized, keywords))
            .peekable();
        if matching.peek().is_some() {
            self.show(ui, label, false, |ui| {
                for (_, _, show) in matching {
                    show(editor, ui);
                }
            });
        }
    }

    fn post_processing(&mut self, ui: &mut egui::Ui, editor: &mut Editor) {
        self.group(
            ui,
            "Post-processing",
            &[
                (true, "fog distance near far color", Editor::fog_settings),
                (
                    true,
                    "height fog base density altitude",
                    Editor::height_fog_settings,
                ),
                (
                    true,
                    "bloom threshold intensity glow",
                    Editor::bloom_settings,
                ),
                (
                    true,
                    "screen edges outline contour crease depth color",
                    Editor::screen_edge_settings,
                ),
                (
                    true,
                    "color grade grading contrast saturation gain",
                    Editor::grade_settings,
                ),
                (
                    true,
                    "ambient occlusion ao ssao radius depth multi-bounce multi bounce",
                    Editor::ao_settings,
                ),
            ],
            editor,
        );
    }
}

fn matches(query: &str, label: &str, keywords: &str) -> bool {
    query
        .split_whitespace()
        .all(|word| label.contains(word) || keywords.contains(word))
}
