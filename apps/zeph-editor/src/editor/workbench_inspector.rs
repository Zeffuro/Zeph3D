use std::{fmt::Debug, hash::Hash, ops::RangeInclusive};

use eframe::egui::{self, RichText};
use zeph_asset::AssetId;

use super::{
    Editor,
    entities::{AnimationAssets, InspectorAssets, ScriptDetails},
    play::AuthoredObservation,
    scene_entities, theme,
};

mod boolean;
pub(super) use boolean::property_checkbox;

pub(super) fn inspector_scroll(ui: &egui::Ui, height: f32) -> egui::ScrollArea {
    let line = ui
        .ctx()
        .options(|options| options.input_options.line_scroll_speed);
    // Keep a row of overlap on a two-line wheel step in short panes.
    let step = (height - ui.spacing().interact_size.y).max(height * 0.25);
    let scale = (step / (2.0 * line).max(1.0)).min(1.0);
    egui::ScrollArea::vertical()
        .max_height(height)
        .min_scrolled_height(0.0)
        .wheel_scroll_multiplier(egui::vec2(1.0, scale))
}

pub(super) fn inspector_identity(
    ui: &mut egui::Ui,
    name: &str,
    stable_id: &str,
    id_hover: &str,
    selection_summary: Option<&str>,
    previewing: bool,
) {
    ui.add(egui::Label::new(RichText::new(name).heading()).truncate())
        .on_hover_text(name);
    inspector_id(ui, stable_id, id_hover, selection_summary, previewing);
}

pub(super) fn inspector_id(
    ui: &mut egui::Ui,
    stable_id: &str,
    id_hover: &str,
    selection_summary: Option<&str>,
    previewing: bool,
) {
    ui.horizontal(|ui| {
        let identity = match selection_summary {
            Some(summary) => RichText::new(summary).weak(),
            None => RichText::new(stable_id)
                .monospace()
                .color(theme::accent(ui)),
        };
        ui.add(egui::Label::new(identity).truncate())
            .on_hover_text(id_hover);
        if previewing {
            ui.colored_label(theme::editing(ui), "Preview");
        }
    });
}

pub(super) enum PropertyState {
    Authored,
    Live,
    Shared,
    Override,
    Inherited,
}

impl PropertyState {
    pub(super) fn show(self, ui: &mut egui::Ui) {
        let (label, help) = match self {
            Self::Authored => ("Authored", "These values belong to the editable project."),
            Self::Live => ("Live", "These values come from the running game."),
            Self::Shared => ("Shared", "Edits to this definition affect its references."),
            Self::Override => ("Override", "This linked item has authored overrides."),
            Self::Inherited => ("Inherited", "These values come from a linked definition."),
        };
        ui.label(RichText::new(label).small().strong())
            .on_hover_text(help);
    }
}

pub(super) fn inspector_toolbar<T>(
    ui: &mut egui::Ui,
    id_salt: impl Hash + Debug,
    filter: &mut String,
    editable: bool,
    action_width: f32,
    action: impl FnOnce(&mut egui::Ui) -> T,
) -> T {
    let available = ui.available_width();
    let mut bounds = ui.available_rect_before_wrap();
    let search_width = available - action_width - ui.spacing().item_spacing.x;
    let (layout, search_width) = if search_width >= 124.0 {
        bounds.set_height(ui.spacing().interact_size.y);
        (
            egui::Layout::left_to_right(egui::Align::Center),
            search_width,
        )
    } else {
        (egui::Layout::top_down(egui::Align::Min), available)
    };
    ui.scope_builder(
        egui::UiBuilder::new()
            .id_salt(id_salt)
            .max_rect(bounds)
            .layout(layout),
        |ui| {
            const SEARCH: &str = "Search properties";
            let field = ui.add_enabled(
                editable,
                egui::TextEdit::singleline(filter)
                    .id_salt("inspector-search")
                    .hint_text(SEARCH)
                    .desired_width(search_width),
            );
            theme::accessible_text_edit(field, SEARCH, filter, usize::MAX);
            action(ui)
        },
    )
    .inner
}

pub(super) fn inspector_button_width(ui: &egui::Ui, label: &str) -> f32 {
    button_text_width(ui, label).max(ui.spacing().interact_size.x)
}

pub(super) fn button_text_width(ui: &egui::Ui, label: &str) -> f32 {
    let font = egui::TextStyle::Button.resolve(ui.style());
    let text_width = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font, egui::Color32::WHITE)
        .size()
        .x;
    text_width.ceil() + 2.0 * ui.spacing().button_padding.x
}

pub(super) fn matches_property_filter(filter: &str, labels: &[&str]) -> bool {
    filter.split_whitespace().all(|word| {
        labels
            .iter()
            .any(|label| label.to_lowercase().contains(word))
    })
}

pub(super) fn property_section<T>(
    ui: &mut egui::Ui,
    title: &str,
    default_open: bool,
    searching: bool,
    contents: impl FnOnce(&mut egui::Ui) -> T,
) -> Option<T> {
    if searching {
        return Some(
            ui.push_id(("property-result", title), |ui| {
                ui.strong(title);
                contents(ui)
            })
            .inner,
        );
    }
    let response = egui::CollapsingHeader::new(title)
        .default_open(default_open)
        .show(ui, contents);
    if response.header_response.changed() {
        return None;
    }
    response.body_returned
}

pub(super) fn property_row<T>(
    ui: &mut egui::Ui,
    title: &str,
    contents: impl FnOnce(&mut egui::Ui, egui::Id) -> T,
) -> T {
    property_row_with(ui, title, PropertyRowOptions::default(), |ui, label| {
        contents(ui, label.id)
    })
    .0
}

pub(super) fn property_number_text(
    formatter: &egui::style::NumberFormatter,
    value: f64,
    decimals: RangeInclusive<usize>,
    bounds: Option<&RangeInclusive<f64>>,
) -> String {
    // DragValue reparses the displayed text when focus leaves an untouched field.
    let authored = value as f32;
    let text = formatter.format(value, decimals);
    if text.parse::<f64>().is_ok_and(|parsed| {
        (parsed as f32).to_bits() == authored.to_bits()
            && bounds.is_none_or(|range| range.contains(&parsed))
    }) {
        return text;
    }
    let short = authored.to_string();
    if bounds.is_none_or(|range| short.parse::<f64>().is_ok_and(|n| range.contains(&n))) {
        short
    } else {
        value.to_string()
    }
}

#[derive(Default)]
pub(super) struct PropertyRowOptions<'a> {
    pub help: Option<&'a str>,
    pub origin: Option<PropertyRowOrigin>,
    pub toggle_label: bool,
    pub axis_property: Option<&'a str>,
    pub min_value_width: f32,
    pub action: Option<PropertyAction<'a>>,
}

#[derive(Clone, Copy)]
pub(super) enum PropertyRowOrigin {
    Inherited,
    Override,
    Mixed,
}

impl PropertyRowOrigin {
    pub(super) fn label_and_help(self) -> (&'static str, &'static str) {
        match self {
            Self::Inherited => ("Inherited", "This property follows its prefab source."),
            Self::Override => ("Override", "This property has a local prefab override."),
            Self::Mixed => (
                "Mixed origins",
                "The selection includes properties with different sources.",
            ),
        }
    }

    pub(super) fn show(self, ui: &mut egui::Ui) {
        let (name, help) = self.label_and_help();
        ui.label(RichText::new(name).small()).on_hover_text(help);
    }
}

pub(super) struct PropertyAction<'a> {
    pub label: &'a str,
    pub enabled: bool,
    pub help: &'a str,
}

pub(super) fn property_row_with<T>(
    ui: &mut egui::Ui,
    title: &str,
    options: PropertyRowOptions<'_>,
    contents: impl FnOnce(&mut egui::Ui, egui::Response) -> T,
) -> (T, bool) {
    let axis_property = options.axis_property;
    let wide = ui.available_width() >= 230.0;
    let label = |ui: &mut egui::Ui| {
        let label =
            egui::Label::new(title)
                .halign(egui::Align::Min)
                .sense(if options.toggle_label {
                    egui::Sense::CLICK
                } else {
                    egui::Sense::hover()
                });
        let response = if wide {
            let width = (ui.available_width() * 0.42).clamp(112.0, 170.0);
            ui.add_sized([width, ui.spacing().interact_size.y], label.truncate())
        } else {
            ui.add(label.wrap())
        };
        if let Some(property) = axis_property {
            theme::qualify_axis_label(&response, property, title);
        }
        response.on_hover_text(options.help.unwrap_or(title))
    };
    let field = |ui: &mut egui::Ui, label| {
        let Some(action) = options.action else {
            return (ui.vertical(|ui| contents(ui, label)).inner, false);
        };
        let mut bounds = ui.available_rect_before_wrap();
        bounds.set_height(ui.spacing().interact_size.y);
        ui.scope_builder(
            egui::UiBuilder::new().max_rect(bounds).layout(
                egui::Layout::right_to_left(egui::Align::Center)
                    .with_main_wrap(options.min_value_width > 0.0),
            ),
            |ui| {
                let button =
                    ui.add_enabled(action.enabled, egui::Button::new(action.label).small());
                ui.ctx().accesskit_node_builder(button.id, |node| {
                    node.set_label(match axis_property {
                        Some(property) => format!("{} {property} {title}", action.label),
                        None => format!("{} {title}", action.label),
                    });
                    node.set_description(action.help);
                });
                let clicked = button
                    .on_hover_text(action.help)
                    .on_disabled_hover_text(action.help)
                    .clicked();
                if ui.available_rect_before_wrap().width() < options.min_value_width {
                    ui.end_row();
                }
                let value = ui
                    .with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        contents(ui, label)
                    })
                    .inner;
                (value, clicked)
            },
        )
        .inner
    };
    ui.push_id(title, |ui| {
        let field = |ui: &mut egui::Ui, label| {
            if let Some(origin) = options.origin {
                ui.vertical(|ui| {
                    let result = field(ui, label);
                    origin.show(ui);
                    result
                })
                .inner
            } else {
                field(ui, label)
            }
        };
        if wide {
            ui.horizontal_top(|ui| {
                let label = label(ui);
                field(ui, label)
            })
            .inner
        } else {
            let label = label(ui);
            field(ui, label)
        }
    })
    .inner
}

impl Editor {
    pub(super) fn can_begin_behavior_graph_binding(&self) -> bool {
        self.scene_navigation_enabled()
            && !self.ui_inspector_active()
            && scene_entities(&self.session, &self.selected)
                .and_then(|scene| self.entities.behavior_graph_target(scene))
                .is_some()
    }

    pub(super) fn begin_behavior_graph_binding(&mut self, graph: AssetId) -> bool {
        if !self.can_begin_behavior_graph_binding()
            || !self
                .session
                .project()
                .behavior_graphs()
                .contains_key(&graph)
        {
            return false;
        }
        let Some(entity) = self.entities.selected() else {
            return false;
        };
        let entity = entity.to_owned();
        self.entities
            .assign_behavior_graph(&self.selected, &entity, graph);
        true
    }

    pub(super) fn inspector_header(&mut self, ui: &mut egui::Ui) {
        if self.following_live_scene() {
            self.prepare_play_hierarchy();
            self.play_inspector_header(ui);
            return;
        }
        let mode = self.inspector_mode();
        let project = self.session.project();
        let Ok(index) = project.scene_index(Some(&self.selected)) else {
            return;
        };
        let scene = &project.scenes[index];
        if let Some(entities) = scene.entities() {
            let observation = self
                .play
                .authored_observation
                .as_mut()
                .and_then(AuthoredObservation::visible_hierarchy);
            let observing = observation.is_some();
            let hierarchy = observation.unwrap_or(&mut self.entities);
            let (selected, add) = hierarchy.inspector_header(
                ui,
                &self.selected,
                entities,
                mode,
                !observing,
                Some(project),
            );
            if let Some(add) = add {
                self.execute(add);
            }
            if selected {
                if !observing {
                    self.character_collider_inspector_action(ui);
                    self.player_rig_inspector_action(ui);
                    self.goal_inspector_action(ui);
                }
                ui.separator();
                return;
            }
        }
        let title = &self.session.project().scenes[index].title;
        ui.add(egui::Label::new(RichText::new(title).heading()).truncate())
            .on_hover_text(title);
        ui.weak("Scene properties");
        PropertyState::Authored.show(ui);
        ui.separator();
    }

    pub(super) fn inspector(&mut self, ui: &mut egui::Ui) {
        self.prepare_play_hierarchy();
        if self.following_live_scene() && self.inspecting_spawned_entity() {
            return;
        }
        ui.visuals_mut().indent_has_left_vline = false;
        if !self.play.active() && self.inspecting_player() {
            self.character_controller_inspector(ui);
        }
        let mode = self.inspector_mode();
        let project = self.session.project();
        let observation = self
            .play
            .authored_observation
            .as_mut()
            .and_then(AuthoredObservation::visible_hierarchy);
        let observing = observation.is_some();
        let (definition, hierarchy, renderer) =
            match self.play.session.as_mut().filter(|_| !observing) {
                Some(play) => (
                    &project.scenes[play.scene],
                    play.visiting_hierarchy
                        .as_deref_mut()
                        .unwrap_or(&mut self.entities),
                    Some(&play.renderer),
                ),
                None => {
                    let Ok(index) = project.scene_index(Some(&self.selected)) else {
                        return;
                    };
                    let hierarchy = observation.unwrap_or(&mut self.entities);
                    (&project.scenes[index], hierarchy, None)
                }
            };
        let visiting = definition.id != self.selected;
        if let Some(scene) = definition.entities() {
            let current = renderer
                .zip(hierarchy.selected())
                .filter(|_| hierarchy.selection_count() == 1);
            let script_details = self.document.as_ref().map(|_| ScriptDetails {
                assets: &self.assets,
                luau_fault: current
                    .and_then(|(renderer, entity)| renderer.entity_script_fault(entity)),
                wasm_fault: current
                    .and_then(|(renderer, entity)| renderer.entity_wasm_fault(entity)),
            });
            let edit = hierarchy.inspector(
                ui,
                &definition.id,
                scene,
                InspectorAssets {
                    project: Some(project),
                    project_root: self.document.as_ref().map(super::Document::root),
                    meshes: self.assets.meshes(),
                    textures: definition
                        .supports_entity_sprites()
                        .then_some(self.assets.textures()),
                    previews: (!self.extensions.current().hide_asset_thumbnails)
                        .then_some(&self.assets),
                    scripts: self.document.as_ref().map(|_| self.assets.scripts()),
                    plugins: self.document.as_ref().map(|_| self.assets.plugins()),
                    script_details,
                    materials: project.materials(),
                    extensions: Some(self.extensions.registry()),
                    animation: Some(AnimationAssets {
                        catalog: self.assets.animations(),
                        project,
                        revision: self.session.revision(),
                        playing: renderer.is_some(),
                    }),
                },
                mode,
            );
            if visiting || observing {
                return;
            }
            self.update_inspector(edit);
            self.retain_marker_size_draft();
            if self.entities.selected().is_some() {
                if self.play.active() && self.inspecting_player() {
                    self.character_controller_inspector(ui);
                }
                self.placed_camera_inspector(ui);
                self.attached_light_inspector(ui);
                self.project_shader_inspector(ui);
                if self.selected_particle_emitter().is_some() {
                    self.particle_settings(ui);
                } else if self.entities.selection_count() != 1
                    || (!self.play.active() && !self.session.has_active_transaction())
                {
                    self.particle_draft = Default::default();
                }
                self.extension_inspector(ui);
                return;
            }
        } else {
            self.cancel_inspector_gesture();
        }
        if !visiting {
            self.scene_properties(ui);
        }
    }

    pub(super) fn scene_settings_panel(&mut self, ui: &mut egui::Ui) {
        ui.visuals_mut().indent_has_left_vline = false;
        let project = self.session.project();
        let Ok(index) = project.scene_index(Some(&self.selected)) else {
            return;
        };
        let title = &project.scenes[index].title;
        ui.add(egui::Label::new(RichText::new(title).heading()).truncate())
            .on_hover_text(title);
        ui.separator();
        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.add_enabled_ui(
                !self.play.active() && !self.session.has_active_transaction(),
                |ui| self.scene_settings_contents(ui),
            );
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inspector_search_has_a_stable_accessible_name_and_accepts_text() {
        use egui::accesskit::{Action, ActionData, ActionRequest, Role, TreeId};

        for width in [190.0, 335.0] {
            let context = egui::Context::default();
            context.enable_accesskit();
            let mut query = String::new();
            let draw = |query: &mut String, editable, events| {
                context.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(width, 420.0),
                        )),
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        inspector_toolbar(ui, "inspector", query, editable, 105.0, |ui| {
                            ui.button("Add Component")
                        });
                    },
                )
            };
            let first = draw(&mut query, true, vec![]);
            let tree = first.platform_output.accesskit_update.unwrap();
            let &(id, _) = tree
                .nodes
                .iter()
                .find(|(_, node)| {
                    node.role() == Role::TextInput && node.label() == Some("Search properties")
                })
                .expect("a named Inspector search input");
            let request = |text: &str| {
                vec![egui::Event::AccessKitActionRequest(ActionRequest {
                    action: Action::SetValue,
                    target_tree: TreeId::ROOT,
                    target_node: id,
                    data: Some(ActionData::Value(text.into())),
                })]
            };
            draw(&mut query, true, request("Camera\r\nDistance"));
            assert_eq!(query, "Camera Distance");
            let disabled = draw(&mut query, false, request("Ignored"));
            assert_eq!(query, "Camera Distance");
            let disabled_tree = disabled.platform_output.accesskit_update.unwrap();
            assert!(disabled_tree.nodes.iter().any(|(target, node)| {
                *target == id && node.label() == Some("Search properties") && node.is_disabled()
            }));
        }
    }

    #[test]
    fn property_rows_align_long_labels_and_actions_at_supported_scales() {
        for zoom in [1.0, 1.25, 1.5, 2.0] {
            for width in [190.0, 246.0, 335.0] {
                let context = egui::Context::default();
                context.set_zoom_factor(zoom);
                let mut columns = [(egui::Rect::NOTHING, egui::Rect::NOTHING); 2];
                for pass in 0..2 {
                    let _ = context.run_ui(
                        egui::RawInput {
                            screen_rect: Some(egui::Rect::from_min_size(
                                egui::Pos2::ZERO,
                                egui::vec2(width + 16.0, 600.0),
                            )),
                            time: Some(f64::from(pass) / 60.0),
                            ..Default::default()
                        },
                        |ui| {
                            for (index, label) in [
                                "Speed",
                                "Maximale Geschwindigkeit der Spielfigur bei seitlicher Bewegung",
                            ]
                            .into_iter()
                            .enumerate()
                            {
                                let mut value = String::new();
                                let (result, _) = property_row_with(
                                    ui,
                                    label,
                                    PropertyRowOptions {
                                        origin: Some(if index == 0 {
                                            PropertyRowOrigin::Inherited
                                        } else {
                                            PropertyRowOrigin::Mixed
                                        }),
                                        action: Some(PropertyAction {
                                            label: "Revert",
                                            enabled: index != 0,
                                            help: "Reset to the default",
                                        }),
                                        ..Default::default()
                                    },
                                    |ui, label| {
                                        let edit = ui
                                            .add(
                                                egui::TextEdit::singleline(&mut value)
                                                    .desired_width(40.0),
                                            )
                                            .labelled_by(label.id);
                                        (label.rect, edit.rect)
                                    },
                                );
                                columns[index] = result;
                            }
                        },
                    );
                }
                assert_eq!(context.zoom_factor(), zoom);
                assert!((columns[0].1.left() - columns[1].1.left()).abs() < 0.5);
                for (label, field) in columns {
                    assert!(field.width() >= 24.0, "{width} at {zoom}");
                    if width >= 230.0 {
                        assert!(label.right() <= field.left(), "{width} at {zoom}");
                    } else {
                        assert!(label.bottom() <= field.top(), "{width} at {zoom}");
                    }
                }
            }
        }
    }
}
