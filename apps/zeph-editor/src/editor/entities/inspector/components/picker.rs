use super::super::visual::{MachineStart, machine_start};
use eframe::egui;
use zeph_render::components::{
    ANIMATION_STATE_MACHINE_ID, BONE_TRIGGER_3D_ID, CAMERA_OBSTACLE_ID, ComponentDescriptor,
    LUAU_SCRIPT_ID, MOVEMENT_TRAIL_ID, OUTLINE_ID, POINTER_AREA_ID, VISUAL_YAW_ID, WASM_SCRIPT_ID,
    WORLD_SELECTABLE_ID, descriptors,
};
use zeph_render::{
    BEHAVIOR_STATE_MACHINE_ID, EntityVisual, Project,
    editing::{EditCommand, EntityPropertyEdit},
};

use super::{
    ComponentInspector, SelectionView, add_conflict, has_visual_controls, matches_name, physics_2d,
    physics_3d, presence_edit,
};
use crate::editor::{
    character::{SET_CHARACTER, character_controller_edit, character_controller_unavailable},
    keymap::consume_plain_enter_press,
    particles::SET_PARTICLE_EMITTER,
    theme,
    workbench_inspector::inspector_button_width,
};

const ADD_COMPONENT: &str = "Add Component";
const PICKER_WIDTH: f32 = 248.0;
const PICKER_VISIBLE_ROWS: f32 = 17.0;

pub(in super::super) fn add_button_width(ui: &egui::Ui) -> f32 {
    inspector_button_width(ui, ADD_COMPONENT)
}

#[derive(Clone, Copy)]
enum Entry<'a> {
    Registered(&'static ComponentDescriptor),
    ParticleEmitter,
    CharacterController,
    AnimationMachine(Result<MachineStart<'a>, &'static str>),
}

#[derive(Clone, Copy)]
enum Row<'a> {
    Heading(&'static str),
    Component(Entry<'a>),
}

impl Entry<'_> {
    fn label(self) -> &'static str {
        match self {
            Self::Registered(descriptor) => descriptor.label,
            Self::ParticleEmitter => "Particle Emitter",
            Self::CharacterController => "Character Controller",
            Self::AnimationMachine(_) => "Animation State Machine",
        }
    }

    fn id(self) -> &'static str {
        match self {
            Self::Registered(descriptor) => descriptor.id,
            Self::ParticleEmitter => SET_PARTICLE_EMITTER,
            Self::CharacterController => SET_CHARACTER,
            Self::AnimationMachine(_) => ANIMATION_STATE_MACHINE_ID,
        }
    }

    fn category(self) -> &'static str {
        match self {
            Self::ParticleEmitter => "Effects",
            Self::CharacterController => "Gameplay",
            Self::AnimationMachine(_) => "Animation",
            Self::Registered(descriptor)
                if matches!(
                    descriptor.id,
                    BEHAVIOR_STATE_MACHINE_ID | POINTER_AREA_ID | WORLD_SELECTABLE_ID
                ) =>
            {
                "Gameplay"
            }
            Self::Registered(descriptor) if physics_2d::contains(descriptor.id) => "2D",
            Self::Registered(descriptor) if physics_3d::contains(descriptor.id) => "Physics 3D",
            Self::Registered(descriptor) if descriptor.id == BONE_TRIGGER_3D_ID => "Physics 3D",
            Self::Registered(descriptor) if descriptor.id == CAMERA_OBSTACLE_ID => "Camera",
            Self::Registered(descriptor) if descriptor.id == MOVEMENT_TRAIL_ID => "Effects",
            Self::Registered(descriptor)
                if matches!(descriptor.id, LUAU_SCRIPT_ID | WASM_SCRIPT_ID) =>
            {
                "Scripting"
            }
            Self::Registered(descriptor) if descriptor.id.starts_with("zeph/") => "Rendering",
            Self::Registered(_) => "Gameplay",
        }
    }

    fn hover_text(self) -> &'static str {
        match self {
            Self::CharacterController => {
                "Move a character along floors and slopes. Jump starts disabled. For a custom camera, choose Camera from Add root in the Hierarchy and turn on Use for Play in its Inspector."
            }
            Self::AnimationMachine(Ok(start)) if start.replaces_locomotion() => {
                "Turn this visual's Locomotion into editable states and transitions."
            }
            Self::AnimationMachine(_) => {
                "Choose which clips this visual plays using your own states and transitions."
            }
            Self::Registered(descriptor) if descriptor.id == BEHAVIOR_STATE_MACHINE_ID => {
                "Author states and transitions that respond to sensors, timers, gameplay variables, and input. Each state can optionally control movement."
            }
            Self::Registered(descriptor) if descriptor.id == POINTER_AREA_ID => {
                "Add a mouse hit area at this entity's pivot. It can coexist with a visual or physics collider."
            }
            Self::Registered(descriptor) if descriptor.id == WORLD_SELECTABLE_ID => {
                "Include this entity when cycling through World Selection with a keyboard or controller."
            }
            Self::Registered(descriptor) if descriptor.id == OUTLINE_ID => {
                "Add a depth-tested silhouette to a Sprite, Cube, closed opaque mesh, or opaque skinned model."
            }
            Self::Registered(descriptor) if descriptor.id == VISUAL_YAW_ID => {
                "Adjust the direction an imported model faces. Its controller and colliders keep their orientation."
            }
            Self::Registered(descriptor) if physics_2d::contains(descriptor.id) => {
                physics_2d::description(descriptor.id)
            }
            Self::Registered(descriptor) if physics_3d::contains(descriptor.id) => {
                physics_3d::description(descriptor.id)
            }
            Self::Registered(descriptor) if descriptor.id == BONE_TRIGGER_3D_ID => {
                "Detects characters inside a box attached to a joint on the skinned parent."
            }
            _ => self.id(),
        }
    }

    fn unavailable(
        self,
        selection: &SelectionView<'_>,
        project: Option<&Project>,
    ) -> Option<&'static str> {
        match self {
            Self::CharacterController => {
                character_controller_unavailable(selection.active, selection.entities.len())
            }
            Self::AnimationMachine(clip) => clip.err(),
            Self::Registered(descriptor) if descriptor.id == OUTLINE_ID => {
                let project = project?;
                selection
                    .entities
                    .iter()
                    .find_map(|entity| match &entity.visual {
                        Some(EntityVisual::Skinned { asset, .. }) => {
                            project.skinned_outline_unavailable(asset)
                        }
                        _ => None,
                    })
            }
            Self::Registered(descriptor)
                if descriptor.id == BEHAVIOR_STATE_MACHINE_ID && selection.entities.len() != 1 =>
            {
                Some("Select one entity to add a Gameplay State Machine.")
            }
            _ => add_conflict(selection, self.id()),
        }
    }

    fn add(self, selection: &SelectionView<'_>, project: Option<&Project>) -> Option<EditCommand> {
        match self {
            Self::Registered(descriptor) if descriptor.id == BEHAVIOR_STATE_MACHINE_ID => {
                Some(selection.edit(EntityPropertyEdit::BehaviorStateMachine {
                    value: Some(Box::default()),
                }))
            }
            Self::Registered(descriptor) => Some(presence_edit(selection, descriptor.id, true)),
            Self::ParticleEmitter => Some(EditCommand::SetParticleEmitter {
                scene: selection.scene.to_owned(),
                entity: selection.active.id.clone(),
                emitter: Some(Default::default()),
            }),
            Self::CharacterController => character_controller_edit(
                selection.scene,
                selection.authored,
                selection.active,
                selection.entities.len(),
                project,
            )
            .ok(),
            Self::AnimationMachine(start) => Some(selection.edit(start.ok()?.property())),
        }
    }
}

impl ComponentInspector {
    pub(in super::super) fn picker<'a>(
        &mut self,
        ui: &mut egui::Ui,
        editable: bool,
        project: Option<&'a Project>,
        add_query: Option<&str>,
        selection: impl FnOnce() -> Option<SelectionView<'a>>,
    ) -> Option<EditCommand> {
        let button_width = add_button_width(ui);
        let available = ui.available_width();
        let wrap = if available >= button_width {
            egui::TextWrapMode::Extend
        } else {
            egui::TextWrapMode::Wrap
        };
        let response = ui.add_enabled(
            editable,
            egui::Button::new(ADD_COMPONENT)
                .wrap_mode(wrap)
                .min_size(egui::vec2(button_width.min(available), 0.0)),
        );
        let popup = egui::Popup::from_toggle_button_response(&response);
        if !editable || ui.input(|input| !input.focused || input.key_pressed(egui::Key::Escape)) {
            egui::Popup::close_id(ui.ctx(), popup.get_id());
            return None;
        }
        let opening = add_query.or_else(|| (response.clicked() && !popup.is_open()).then_some(""));
        let popup = if add_query.is_some() {
            popup.open_memory(egui::SetOpenCommand::Bool(true))
        } else {
            popup
        };
        let width = (ui.ctx().content_rect().width() - 16.0).clamp(0.0, PICKER_WIDTH);
        popup
            .width(width)
            .gap(4.0)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                let selection = selection()?;
                self.choose_component(ui, &selection, opening, width, project)
                    .and_then(|entry| entry.add(&selection, project))
            })
            .and_then(|response| response.inner)
    }

    fn choose_component<'a>(
        &mut self,
        ui: &mut egui::Ui,
        selection: &SelectionView<'a>,
        opening: Option<&str>,
        width: f32,
        project: Option<&'a Project>,
    ) -> Option<Entry<'a>> {
        if let Some(query) = opening {
            self.add_query.clear();
            self.add_query.push_str(query);
        }
        ui.set_width(width);
        const SEARCH: &str = "Search components";
        const SEARCH_LIMIT: usize = 128;
        let search = ui.add(
            egui::TextEdit::singleline(&mut self.add_query)
                .hint_text(SEARCH)
                .return_key(None)
                .desired_width(f32::INFINITY)
                .char_limit(SEARCH_LIMIT),
        );
        let search = theme::accessible_text_edit(search, SEARCH, &mut self.add_query, SEARCH_LIMIT);
        if opening.is_some() {
            search.request_focus();
        }
        let query = self.add_query.trim().to_ascii_lowercase();
        let physics_2d_available = project
            .and_then(|project| {
                project
                    .scene_index(Some(selection.scene))
                    .ok()
                    .map(|index| &project.scenes[index])
            })
            .is_some_and(|scene| scene.supports_physics_2d());
        let mut entries: Vec<_> = descriptors()
            .iter()
            .filter(|descriptor| !has_visual_controls(descriptor.id))
            .filter(|descriptor| physics_2d_available || !physics_2d::contains(descriptor.id))
            .filter(|descriptor| can_attach(selection, descriptor))
            .map(Entry::Registered)
            .filter(|entry| matches_entry(&query, *entry))
            .collect();
        let emitter = Entry::ParticleEmitter;
        if selection.entities.len() == 1
            && selection
                .authored
                .particle_emitter(&selection.active.id)
                .is_none()
            && matches_entry(&query, emitter)
        {
            entries.push(emitter);
        }
        let controller = Entry::CharacterController;
        if selection.authored.character.is_none()
            && selection.authored.navigation.is_none()
            && selection.authored.duel.is_none()
            && matches_entry(&query, controller)
        {
            entries.push(controller);
        }
        let animated_visual = matches!(
            selection.active.visual,
            Some(EntityVisual::Skinned { .. } | EntityVisual::Sprite { .. })
        );
        if !selection.active.components.has_animation_state_machine()
            && (animated_visual || !query.is_empty())
        {
            let animation = Entry::AnimationMachine(machine_start(selection, project));
            if matches_entry(&query, animation) {
                entries.push(animation);
            }
        }
        entries.sort_by_key(|entry| (entry.category(), entry.label()));
        let mut entry = None;
        if opening.is_none()
            && search.has_focus()
            && ui.input_mut(|input| consume_plain_enter_press(&mut input.events))
        {
            entry = entries
                .iter()
                .copied()
                .find(|entry| entry.unavailable(selection, project).is_none());
        }
        let mut rows = Vec::new();
        let mut category = None;
        for candidate in entries {
            if category != Some(candidate.category()) {
                category = Some(candidate.category());
                rows.push(Row::Heading(candidate.category()));
            }
            rows.push(Row::Component(candidate));
        }
        let row_height = ui.spacing().interact_size.y;
        let height = (PICKER_VISIBLE_ROWS * row_height
            + (PICKER_VISIBLE_ROWS - 1.0) * ui.spacing().item_spacing.y)
            .min(0.6 * ui.ctx().content_rect().height());
        let mut scroll = egui::ScrollArea::vertical()
            .max_height(height)
            .min_scrolled_height(height)
            .auto_shrink([false, false]);
        if opening.is_some() || search.changed() {
            scroll = scroll.vertical_scroll_offset(0.0);
        }
        scroll.show_rows(ui, row_height, rows.len().max(1), |ui, visible| {
            if rows.is_empty() {
                ui.weak(if query.is_empty() {
                    "No components available"
                } else {
                    "No matching components"
                });
                return;
            }
            for &row in &rows[visible] {
                let size = [ui.available_width(), row_height];
                match row {
                    Row::Heading(label) => {
                        ui.add_sized(size, egui::Label::new(egui::RichText::new(label).weak()));
                    }
                    Row::Component(candidate) => {
                        let conflict = candidate.unavailable(selection, project);
                        let response = ui
                            .add_enabled_ui(conflict.is_none(), |ui| {
                                ui.add_sized(
                                    size,
                                    egui::Button::selectable(false, candidate.label()).truncate(),
                                )
                            })
                            .inner
                            .on_hover_text(candidate.hover_text());
                        if let Some(reason) = conflict {
                            response.on_disabled_hover_text(reason);
                        } else if response.clicked() {
                            entry = Some(candidate);
                        }
                    }
                }
            }
        });
        if entry.is_some() {
            ui.close();
        }
        entry
    }
}

fn matches_entry(query: &str, entry: Entry<'_>) -> bool {
    query.split_whitespace().all(|word| {
        matches_name(word, entry.label())
            || matches_name(word, entry.id())
            || matches_name(word, entry.category())
            || (entry.id() == VISUAL_YAW_ID && matches_name(word, "model forward facing"))
            || (matches!(entry, Entry::AnimationMachine(_)) && matches_name(word, "animator"))
    })
}

fn can_attach(selection: &SelectionView<'_>, descriptor: &ComponentDescriptor) -> bool {
    if descriptor.id == VISUAL_YAW_ID {
        let mut visual_for = selection.authored.visual_resolver();
        if !selection
            .entities
            .iter()
            .all(|entity| visual_for(entity).is_some_and(EntityVisual::supports_visual_yaw))
        {
            return false;
        }
    }
    let mut missing = false;
    for entity in &selection.entities {
        match entity.components.get(descriptor.id) {
            Some(record) if record.descriptor().is_none() => return false,
            Some(_) => (),
            None => missing = true,
        }
    }
    missing
}
