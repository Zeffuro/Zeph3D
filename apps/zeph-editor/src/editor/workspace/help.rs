use eframe::egui;

use super::{EditorApp, Panel};
use crate::editor::{
    Editor,
    control::select_authored_entity,
    entities::{StateMachine, StateMachineTarget},
    goal::ADD_GOAL,
    keymap::{consume_plain_enter_press, consume_plain_key},
    scene_entities,
};

mod falling_prop;
mod hud;
mod topics;
mod trigger;
use topics::{TOPICS, Topic};

pub(super) const DOCUMENTATION_URL: &str = "https://zeffuro.github.io/Zeph3D/manual/";
pub(super) const GITHUB_URL: &str = "https://github.com/Zeffuro/Zeph3D";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Destination {
    Panel(Panel),
    PaperGroveProject,
    SourceChanges,
    CapturePrefab,
    RuntimeUi,
    HudBinding,
    InputMap,
    Shortcuts,
    TriggerEvents,
    GoalSetup,
    AddStateMachine(StateMachine),
    InspectStateMachine(StateMachine),
    AddRigidBody3d,
    InspectRigidBody3d,
}

#[derive(Clone, Copy)]
enum Entry<'a> {
    Workflow(&'static Topic),
    Panel(Panel, &'a str),
}

impl<'a> Entry<'a> {
    fn title(self) -> &'a str {
        match self {
            Self::Workflow(topic) => topic.title,
            Self::Panel(_, label) => label,
        }
    }

    fn summary(self) -> &'static str {
        match self {
            Self::Workflow(topic) => topic.summary(),
            Self::Panel(panel, _) => match panel {
                Panel::Viewport => "View the scene and move, rotate, or scale entities.",
                Panel::Hierarchy => {
                    "Find, select, and organize entities and UI widgets in the scene tree."
                }
                Panel::Inspector => {
                    "Edit the selected entity or widget's properties and components."
                }
                Panel::Assets => {
                    "Browse, import, and place the project's models, textures, and other assets."
                }
                Panel::Project => "Find, open, and organize the project's scenes.",
                Panel::Prefabs => "Browse and place reusable entity branches.",
                Panel::SceneSettings => {
                    "Edit lighting, terrain, and other settings for the current scene."
                }
                Panel::Input => "Inspect gameplay input and controller state.",
                Panel::Console => "Read editor and gameplay logs, errors, and warnings.",
                Panel::Profiler => "Inspect frame times and rendering work.",
                Panel::EditHistory => {
                    "Browse edits and return to an earlier or later project state."
                }
                Panel::ScriptEditor => {
                    "Create and edit Luau scripts, Rust scripts and WGSL surface shaders."
                }
                Panel::SourceControl => "Review, stage, and commit changes with Git.",
                Panel::GitHistory => "Browse commits in the current repository.",
                Panel::GitDiff => "Review changes to the selected file.",
                Panel::ExtensionTools => "Open shared tools supplied by enabled editor plugins.",
                Panel::Plugin(_) => "Open a panel supplied by an enabled editor plugin.",
                Panel::Preferences => "Customize editor appearance, shortcuts, and extensions.",
                Panel::ProjectSettings => {
                    "Edit player settings, input bindings, and project defaults."
                }
                Panel::Export => "Validate and package a standalone game.",
                Panel::RuntimeUi => "Design and test the scene's runtime interface.",
            },
        }
    }

    fn matches(self, query: &str) -> bool {
        match self {
            Self::Workflow(topic) => topic.matches(query),
            Self::Panel(..) => matches_words(
                &format!(
                    "{} {} dock docks panel panels tab tabs window reveal hidden",
                    self.title(),
                    self.summary()
                ),
                query,
            ),
        }
    }

    fn destination(self) -> Option<Destination> {
        match self {
            Self::Workflow(topic) => topic.destination,
            Self::Panel(Panel::RuntimeUi, _) => Some(Destination::RuntimeUi),
            Self::Panel(panel, _) => Some(Destination::Panel(panel)),
        }
    }

    fn is_exact(self, query: &str) -> bool {
        self.title().eq_ignore_ascii_case(query)
            || matches!(self, Self::Workflow(topic) if topic.exact_action(query))
    }
}

fn matches_words(text: &str, query: &str) -> bool {
    let text = text.to_lowercase();
    query.split_whitespace().all(|word| text.contains(word))
}

#[derive(Default)]
pub(super) struct Help {
    open: bool,
    focus_search: bool,
    query: String,
    selected: Option<usize>,
    trigger: trigger::Choice,
    hud: hud::Choice,
}

impl Help {
    pub(super) fn open(&mut self, ctx: &egui::Context) {
        self.open = true;
        self.focus_search = true;
        self.query.clear();
        self.selected = None;
        self.trigger = Default::default();
        self.hud = Default::default();
        ctx.request_repaint();
    }

    pub(super) fn is_open(&self) -> bool {
        self.open
    }

    pub(super) fn shortcut(ui: &egui::Ui) -> bool {
        ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::F1))
    }

    pub(super) fn choose_paper_grove_from_projects(&mut self, ctx: &egui::Context) -> bool {
        self.show(ctx, false, false, std::iter::empty(), None)
            == Some(Destination::PaperGroveProject)
    }

    fn show<'a>(
        &mut self,
        ctx: &egui::Context,
        project_open: bool,
        extension_panels: bool,
        plugin_panels: impl Iterator<Item = (Panel, &'a str)>,
        editor: Option<&Editor>,
    ) -> Option<Destination> {
        if !self.open {
            return None;
        }
        let screen = ctx.content_rect().size();
        let search_id = egui::Id::new("workflow-query");
        let modal = egui::Modal::new(egui::Id::new("zeph-editor-help")).show(ctx, |ui| {
            ui.set_width((screen.x - 56.0).clamp(200.0, 620.0));
            ui.heading("Find a workflow");
            let (offset, enter) = if ui.memory(|memory| memory.has_focus(search_id)) {
                ui.input_mut(|input| {
                    use egui::Key;
                    (
                        isize::from(consume_plain_key(&mut input.events, Key::ArrowDown))
                            - isize::from(consume_plain_key(&mut input.events, Key::ArrowUp)),
                        consume_plain_enter_press(&mut input.events),
                    )
                })
            } else {
                (0, false)
            };
            let search = ui.add(
                egui::TextEdit::singleline(&mut self.query)
                    .id(search_id)
                    .return_key(None)
                    .hint_text("Search workflows and panels")
                    .desired_width(f32::INFINITY),
            );
            if std::mem::take(&mut self.focus_search) {
                search.request_focus();
            }
            if search.changed() {
                self.selected = None;
            }
            let query = self.query.trim().to_lowercase();
            let panels = Panel::ALL
                .into_iter()
                .filter(|&panel| panel != Panel::ExtensionTools || extension_panels)
                .map(|panel| {
                    let label = if panel == Panel::RuntimeUi {
                        "UI Design"
                    } else {
                        panel.label()
                    };
                    (panel, label)
                })
                .chain(plugin_panels);
            let mut results = TOPICS
                .iter()
                .map(Entry::Workflow)
                .chain(panels.map(|(panel, label)| Entry::Panel(panel, label)))
                .enumerate()
                .filter(|(_, entry)| entry.matches(&query))
                .collect::<Vec<_>>();
            results.sort_by_key(|(_, entry)| !entry.is_exact(&query));
            let row = results
                .iter()
                .position(|(index, _)| Some(*index) == self.selected)
                .unwrap_or(0)
                .saturating_add_signed(offset)
                .min(results.len().saturating_sub(1));
            ui.add_space(6.0);
            let mut selected = results.get(row).map(|(index, _)| *index);
            egui::ScrollArea::vertical()
                .id_salt("workflow-results")
                .max_height((screen.y * 0.30).max(85.0))
                .show(ui, |ui| {
                    if results.is_empty() {
                        ui.label("No workflows or panels match this search.");
                    }
                    for &(index, entry) in &results {
                        let active = selected == Some(index);
                        let response = ui.selectable_label(active, entry.title());
                        if active && (offset != 0 || search.changed()) {
                            response.scroll_to_me(None);
                        }
                        if response.clicked() {
                            selected = Some(index);
                            search.request_focus();
                        }
                    }
                });
            self.selected = selected;
            ui.separator();
            let entry = results
                .iter()
                .find_map(|&(index, entry)| (Some(index) == selected).then_some(entry));
            if let Some(entry) = entry {
                ui.strong(entry.title());
                egui::ScrollArea::vertical()
                    .id_salt(("workflow-summary", entry.title()))
                    .max_height((screen.y * 0.24).max(65.0))
                    .show(ui, |ui| ui.label(entry.summary()));
            }
            let mut destination = entry.and_then(Entry::destination);
            let can_open_destination =
                project_open || destination == Some(Destination::PaperGroveProject);
            if !can_open_destination && destination.is_some() {
                ui.weak("Open or create a project to use this panel.");
            }
            let trigger = if destination == Some(Destination::TriggerEvents) {
                editor.map(|editor| self.trigger.show(ui, editor))
            } else {
                None
            };
            let hud = if destination == Some(Destination::HudBinding) {
                editor.map(|editor| self.hud.show(ui, editor))
            } else {
                None
            };
            if matches!(hud, Some(hud::Availability::Scenes)) {
                destination = Some(Destination::Panel(Panel::Project));
            }
            if let (Some(Destination::AddStateMachine(machine)), Some(editor)) =
                (destination, editor)
            {
                match state_machine_target(editor, machine) {
                    Ok(StateMachineTarget::Add) => {}
                    Ok(StateMachineTarget::Existing) => {
                        destination = Some(Destination::InspectStateMachine(machine));
                    }
                    Err(reason) => {
                        ui.weak(reason);
                        destination = Some(Destination::Panel(Panel::Hierarchy));
                    }
                }
            }
            let blocked = match (destination, editor) {
                (Some(Destination::GoalSetup), Some(editor)) => editor.action_unavailable(ADD_GOAL),
                (Some(Destination::AddRigidBody3d), Some(editor)) => {
                    if editor.play.active() {
                        Some("Stop Play to edit Rigid Body 3D.")
                    } else if !editor.scene_navigation_enabled() {
                        Some("Finish or cancel the current edit to open the rigid body setup.")
                    } else {
                        let (next, explanation) = falling_prop::destination(editor);
                        destination = Some(next);
                        if let Some(explanation) = explanation {
                            ui.weak(explanation);
                        }
                        None
                    }
                }
                (Some(Destination::SourceChanges), Some(editor)) if editor.assets.is_busy() => {
                    Some("Wait for the current asset job to finish.")
                }
                (Some(Destination::CapturePrefab), Some(editor))
                    if !editor.scene_navigation_enabled() =>
                {
                    Some("Stop Play or finish the active edit to save a prefab.")
                }
                (Some(Destination::CapturePrefab), Some(editor))
                    if scene_entities(&editor.session, &editor.selected).is_none() =>
                {
                    ui.weak("Open an editable 3D entity scene to save a branch as a prefab.");
                    destination = Some(Destination::Panel(Panel::Project));
                    None
                }
                (Some(Destination::CapturePrefab), Some(editor))
                    if editor.entities.selection_count() == 0 =>
                {
                    ui.weak("Select a branch in the Hierarchy to save it as a prefab.");
                    destination = Some(Destination::Panel(Panel::Hierarchy));
                    None
                }
                (Some(Destination::AddStateMachine(_)), Some(editor))
                    if !editor.scene_navigation_enabled() =>
                {
                    Some("Stop Play or finish the active edit to open Add Component.")
                }
                _ => None,
            };
            if let Some(explanation) = blocked {
                ui.weak(explanation);
            }
            ui.horizontal(|ui| {
                let mut open = None;
                if can_open_destination && let Some(destination) = destination {
                    let context_label = trigger
                        .map(trigger::Availability::label)
                        .or_else(|| hud.map(hud::Availability::label));
                    let text = context_label.map_or_else(
                        || match entry {
                            Some(Entry::Panel(_, label)) => format!("Open {label}"),
                            _ => destination.label(),
                        },
                        str::to_owned,
                    );
                    let enabled = blocked.is_none()
                        && trigger.is_none_or(trigger::Availability::can_open)
                        && hud.is_none_or(hud::Availability::can_open);
                    if ui.add_enabled(enabled, egui::Button::new(text)).clicked()
                        || enabled && enter
                    {
                        open = Some(destination);
                    }
                }
                if let Some(Entry::Workflow(topic)) = entry {
                    ui.hyperlink_to("Read manual", topic.manual_url());
                }
                (open, ui.button("Close").clicked())
            })
            .inner
        });
        let (destination, close) = modal.inner;
        if destination.is_some() || close || modal.should_close() {
            self.open = false;
            ctx.memory_mut(|memory| memory.surrender_focus(search_id));
        }
        destination
    }
}

impl Destination {
    fn label(self) -> String {
        let view = match self {
            Self::Panel(panel) => panel.label(),
            Self::PaperGroveProject => return "Set up Paper Grove Trail…".into(),
            Self::SourceChanges => return "Review changes…".into(),
            Self::CapturePrefab => return "Save selection as prefab…".into(),
            Self::RuntimeUi => "UI Design",
            Self::HudBinding => "Gameplay text",
            Self::InputMap => "Input Map",
            Self::Shortcuts => "Keyboard Shortcuts",
            Self::TriggerEvents => "Trigger events",
            Self::GoalSetup => "Goal / Finish",
            Self::AddStateMachine(_) => return "Open Add Component".into(),
            Self::InspectStateMachine(machine) => machine.label(),
            Self::AddRigidBody3d => return "Open Add Component".into(),
            Self::InspectRigidBody3d => "Rigid Body 3D",
        };
        format!("Open {view}")
    }
}

fn state_machine_target(
    editor: &Editor,
    machine: StateMachine,
) -> Result<StateMachineTarget, &'static str> {
    let scene = scene_entities(&editor.session, &editor.selected)
        .filter(|_| !editor.ui_inspector_active())
        .ok_or("Select one entity in the Hierarchy.")?;
    editor
        .entities
        .state_machine_target(machine, &editor.selected, scene, editor.session.project())
}

impl EditorApp {
    pub(super) fn show_help(&mut self, ctx: &egui::Context) {
        let extensions = &self.editor.extensions;
        let panels = extensions
            .dock_panels()
            .map(|(id, label)| (Panel::Plugin(id), label));
        let Some(destination) = self.help.show(
            ctx,
            true,
            extensions.has_shared_panels(),
            panels,
            Some(&self.editor),
        ) else {
            return;
        };
        let result = match destination {
            Destination::Panel(panel) => self.open_tool(panel),
            Destination::PaperGroveProject => {
                self.start_paper_grove_dialog();
                Ok(())
            }
            Destination::SourceChanges => self
                .open_tool(Panel::Assets)
                .and_then(|()| self.editor.assets.review_sources_from_workflow()),
            Destination::CapturePrefab => self.editor.open_selected_prefab_capture(),
            Destination::RuntimeUi => self.open_runtime_ui_tool(None),
            Destination::HudBinding => {
                if !self.editor.finish_ui_widget_input(ctx) {
                    return;
                }
                let widget = self.help.hud.take();
                let focus_binding = widget.is_some();
                self.open_runtime_ui_tool(widget).map(|()| {
                    if focus_binding {
                        self.editor.focus_runtime_ui_gameplay_text();
                    }
                })
            }
            Destination::InputMap => self.open_tool(Panel::ProjectSettings).map(|()| {
                self.editor.show_project_input_map();
            }),
            Destination::Shortcuts => self.open_shortcut_preferences(),
            Destination::GoalSetup => self.editor.invoke_action(ADD_GOAL, None),
            Destination::TriggerEvents => match self.help.trigger.take() {
                Some(id) => self.open_tool(Panel::Inspector).and_then(|()| {
                    if self.editor.entities.selection_count() != 1
                        || self.editor.entities.selected() != Some(id.as_str())
                    {
                        select_authored_entity(&mut self.editor, Some(&id), false)?;
                    }
                    self.editor.entities.reveal_trigger_events();
                    Ok(())
                }),
                None => self.open_tool(Panel::SceneSettings),
            },
            Destination::AddStateMachine(machine) => self.open_tool(Panel::Inspector).map(|()| {
                self.editor.entities.open_state_machine_picker(machine);
                ctx.request_repaint();
            }),
            Destination::InspectStateMachine(machine) => {
                self.open_tool(Panel::Inspector).map(|()| {
                    self.editor.entities.reveal_state_machine(machine);
                })
            }
            Destination::AddRigidBody3d => self.open_tool(Panel::Inspector).map(|()| {
                self.editor.entities.open_rigid_body_3d_picker();
                ctx.request_repaint();
            }),
            Destination::InspectRigidBody3d => self.open_tool(Panel::Inspector).map(|()| {
                self.editor.entities.reveal_rigid_body_3d();
                ctx.request_repaint();
            }),
        };
        if let Err(error) = result {
            self.editor.error = Some(format!("{}: {error:#}", destination.label()));
        }
    }
}

#[cfg(test)]
mod tests;
