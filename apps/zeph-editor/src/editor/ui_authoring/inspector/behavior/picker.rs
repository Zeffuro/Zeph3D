use eframe::egui;
use zeph_asset::AssetId;
use zeph_render::{Project, Scene, SceneUiAction, WidgetUiOperation};
use zeph_ui::{Document, Intent, Layer};

use crate::editor::theme;

use super::{host_action_label, intent_label, is_named_action, scene_target_label};

pub(super) enum Choice {
    Intent(Intent),
    Named(AssetId),
    Signal,
    List,
}

#[derive(Clone, Copy)]
pub(super) enum Selection<'a> {
    Intent(&'a Intent),
    Signal,
    List,
    None,
}

impl Selection<'_> {
    fn matches(self, choice: &Choice) -> bool {
        match (self, choice) {
            (Self::Intent(current), Choice::Intent(intent)) => current == intent,
            (Self::Intent(Intent::HostAction { id }), Choice::Named(_)) => is_named_action(id),
            (Self::Signal, Choice::Signal) | (Self::List, Choice::List) => true,
            _ => false,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum Scope<'a> {
    Button {
        document: &'a Document,
        project: &'a Project,
        layer: Layer,
    },
    Ordered,
}

#[derive(Clone, Copy, Default)]
enum Page {
    #[default]
    Actions,
    Operations,
    WidgetTargets(WidgetUiOperation),
    SaveSlots(SlotOperation),
}

impl Page {
    fn title(self) -> &'static str {
        match self {
            Self::Actions => "Actions",
            Self::Operations => "Widget operations",
            Self::WidgetTargets(operation) => operation.label(),
            Self::SaveSlots(operation) => operation.label(),
        }
    }

    fn parent(self) -> Option<Self> {
        match self {
            Self::Actions => None,
            Self::WidgetTargets(_) => Some(Self::Operations),
            Self::Operations | Self::SaveSlots(_) => Some(Self::Actions),
        }
    }

    fn search_hint(self) -> &'static str {
        match self {
            Self::Actions | Self::Operations => "Search actions",
            Self::WidgetTargets(_) => "Search widgets",
            Self::SaveSlots(_) => "Search slots",
        }
    }
}

#[derive(Clone, Copy)]
enum SlotOperation {
    Save,
    Load,
}

impl SlotOperation {
    fn label(self) -> &'static str {
        match self {
            Self::Save => "Save slot",
            Self::Load => "Load slot",
        }
    }

    fn id(self, slot: &str) -> Option<AssetId> {
        let operation = match self {
            Self::Save => "save",
            Self::Load => "load",
        };
        AssetId::parse(format!("save_slot/{operation}/{slot}")).ok()
    }
}

#[derive(Clone, Default)]
struct State {
    page: Page,
    query: String,
}

enum Destination {
    Choose(Choice),
    Browse(Page),
}

struct Entry {
    label: String,
    destination: Destination,
}

impl Entry {
    fn choice(label: impl Into<String>, choice: Choice) -> Self {
        Self {
            label: label.into(),
            destination: Destination::Choose(choice),
        }
    }

    fn intent(intent: Intent) -> Self {
        Self::choice(intent_label(&intent), Choice::Intent(intent))
    }

    fn host(label: impl Into<String>, id: AssetId) -> Self {
        Self::choice(label, Choice::Intent(Intent::HostAction { id }))
    }

    fn browse(page: Page) -> Self {
        Self {
            label: page.title().into(),
            destination: Destination::Browse(page),
        }
    }
}

type Group = (&'static str, Vec<Entry>);

fn caret_button(
    ui: &mut egui::Ui,
    button: egui::Button<'_>,
    direction: egui::Vec2,
) -> egui::Response {
    let id = ui.next_auto_id().with("caret");
    let row = button
        .right_text(egui::Atom::custom(id, [10.0, 10.0]))
        .atom_ui(ui);
    if let Some(rect) = row.rect(id) {
        let center = rect.center();
        let base = center - direction * 1.5;
        let side = direction.rot90() * 3.5;
        let stroke = ui.style().interact(&row.response).fg_stroke;
        ui.painter().add(egui::Shape::line(
            vec![base - side, center + direction * 2.0, base + side],
            stroke,
        ));
    }
    row.response
}

pub(super) fn show(
    ui: &mut egui::Ui,
    label_id: egui::Id,
    label: &str,
    selected: Selection<'_>,
    scene: &Scene,
    scope: Scope<'_>,
) -> Option<Choice> {
    let trigger = egui::Button::new(label).truncate().min_size(egui::vec2(
        ui.available_width(),
        ui.spacing().interact_size.y,
    ));
    let response = caret_button(ui, trigger, egui::Vec2::Y)
        .labelled_by(label_id)
        .on_hover_text(label);
    let popup = egui::Popup::from_toggle_button_response(&response)
        .align_alternatives(&[
            egui::RectAlign::BOTTOM_END,
            egui::RectAlign::TOP_START,
            egui::RectAlign::TOP_END,
        ])
        .gap(4.0)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
    let id = popup.get_id();
    if !response.enabled() {
        egui::Popup::close_id(ui.ctx(), id);
        return None;
    }
    let opening = response.clicked() && !popup.is_open();
    let screen = ui.ctx().content_rect();
    let width = (screen.width() - 24.0).clamp(0.0, 384.0);
    let height = (screen.height() * 0.62)
        .min(360.0)
        .min((screen.height() - 84.0).max(0.0));
    popup
        .width(width)
        .show(|ui| {
            ui.set_width(width);
            let state_id = id.with("action-picker");
            let mut state: State = if opening {
                State::default()
            } else {
                ui.data_mut(|data| data.get_temp(state_id))
                    .unwrap_or_default()
            };
            let search_id = id.with("action-picker-search");
            let mut focus_search = opening;
            if let Some(parent) = state.page.parent() {
                ui.horizontal_wrapped(|ui| {
                    if ui.button("Back").clicked() {
                        state.page = parent;
                        state.query.clear();
                        focus_search = true;
                    }
                    ui.strong(state.page.title());
                });
            }
            if matches!(state.page, Page::Operations | Page::WidgetTargets(_))
                && scene.script_widgets().next().is_none()
            {
                ui.weak("Set a Script name on a widget to target it.");
                ui.data_mut(|data| data.insert_temp(state_id, state));
                return None;
            }
            const SEARCH_LIMIT: usize = 128;
            let label = state.page.search_hint();
            let search = ui.add(
                egui::TextEdit::singleline(&mut state.query)
                    .id(search_id)
                    .hint_text(label)
                    .desired_width(f32::INFINITY)
                    .return_key(None)
                    .char_limit(SEARCH_LIMIT),
            );
            let search = theme::accessible_text_edit(search, label, &mut state.query, SEARCH_LIMIT);
            if focus_search {
                search.request_focus();
            }
            let query = state.query.trim().to_lowercase();
            let mut scroll = egui::ScrollArea::vertical()
                .id_salt(state.page.title())
                .min_scrolled_height(height)
                .max_height(height)
                .auto_shrink([false, true]);
            if opening || search.changed() {
                scroll = scroll.vertical_scroll_offset(0.0);
            }
            let destination = scroll
                .show(ui, |ui| {
                    let enter = !query.is_empty()
                        && search.has_focus()
                        && ui.input_mut(|input| {
                            crate::editor::keymap::consume_plain_enter_press(&mut input.events)
                        });
                    show_entries(
                        ui,
                        selected,
                        groups(scene, scope, state.page, &query),
                        &query,
                        enter,
                    )
                })
                .inner;
            if let Some(Destination::Browse(page)) = destination {
                state = State {
                    page,
                    query: String::new(),
                };
                search.request_focus();
            }
            if let Some(Destination::Choose(choice)) = destination {
                ui.data_mut(|data| data.remove::<State>(state_id));
                egui::Popup::close_id(ui.ctx(), id);
                return Some(choice);
            }
            ui.data_mut(|data| data.insert_temp(state_id, state));
            None
        })
        .and_then(|output| output.inner)
}

fn show_entries(
    ui: &mut egui::Ui,
    selected: Selection<'_>,
    groups: Vec<Group>,
    query: &str,
    enter: bool,
) -> Option<Destination> {
    let mut visible = false;
    let mut selected_destination = None;
    for (heading, entries) in groups {
        let mut first = true;
        for entry in entries.into_iter().filter(|entry| {
            if query.is_empty() {
                return true;
            }
            let label = entry.label.to_lowercase();
            query.split_whitespace().all(|word| label.contains(word))
        }) {
            if first && !heading.is_empty() {
                if visible {
                    ui.add_space(4.0);
                }
                ui.weak(heading);
            }
            first = false;
            let button = match &entry.destination {
                Destination::Choose(choice) => {
                    egui::Button::selectable(selected.matches(choice), entry.label)
                }
                Destination::Browse(_) => egui::Button::new(entry.label).frame_when_inactive(false),
            }
            .wrap()
            .min_size(egui::vec2(
                ui.available_width(),
                ui.spacing().interact_size.y,
            ));
            let response = if matches!(entry.destination, Destination::Browse(_)) {
                caret_button(ui, button, egui::Vec2::X)
            } else {
                ui.add(button)
            };
            if response.clicked() || (enter && !visible) {
                selected_destination = Some(entry.destination);
            }
            visible = true;
        }
    }
    if !visible {
        ui.weak(if query.is_empty() {
            "No actions available"
        } else {
            "No matching actions"
        });
    }
    selected_destination
}

fn groups(scene: &Scene, scope: Scope<'_>, page: Page, query: &str) -> Vec<Group> {
    match page {
        Page::Actions => action_groups(scene, scope, query),
        Page::Operations => vec![("", widget_operations())],
        Page::WidgetTargets(operation) => vec![(
            "",
            scene
                .script_widgets()
                .filter_map(|(name, _)| Some(Entry::host(name, operation.action_id(name).ok()?)))
                .collect(),
        )],
        Page::SaveSlots(operation) => {
            let Scope::Button { project, .. } = scope else {
                return Vec::new();
            };
            vec![(
                "",
                project
                    .gameplay_saves()
                    .into_iter()
                    .flat_map(|settings| &settings.slots)
                    .filter_map(|slot| Some(Entry::host(slot, operation.id(slot)?)))
                    .collect(),
            )]
        }
    }
}

fn widget_operations() -> Vec<Entry> {
    WidgetUiOperation::ALL
        .into_iter()
        .map(|operation| Entry::browse(Page::WidgetTargets(operation)))
        .collect()
}

fn action_groups(scene: &Scene, scope: Scope<'_>, query: &str) -> Vec<Group> {
    let gameplay = scene
        .gameplay_ui_actions()
        .filter_map(|(id, _)| {
            let id = AssetId::parse(id).ok()?;
            Some(Entry::host(host_action_label(&id), id))
        })
        .collect();
    let mut behavior = Vec::new();
    if scene.entities().is_some() {
        behavior.push(Entry::choice("Emit UI signal", Choice::Signal));
        behavior.push(Entry::browse(Page::Operations));
        if matches!(scope, Scope::Button { .. }) {
            behavior.push(Entry::choice("Action list", Choice::List));
        }
    }
    let mut groups = Vec::new();
    if let Scope::Button { layer, .. } = scope {
        groups.push(("Menu", menu_actions(scene, layer)));
    }
    groups.push(("Widget and script", behavior));
    if !query.is_empty() && scene.entities().is_some() {
        groups.push(("Widget operations", widget_operations()));
    }
    if let Scope::Button { project, layer, .. } = scope
        && SceneUiAction::Quit.available_on(layer)
    {
        let mut entries = vec![
            Entry::host("Restart scene", known_action(SceneUiAction::RESTART_ID)),
            Entry::host("Quit game", known_action("scene/quit")),
        ];
        if project.gameplay_saves().is_some() {
            entries.extend(
                [SlotOperation::Save, SlotOperation::Load]
                    .map(|operation| Entry::browse(Page::SaveSlots(operation))),
            );
        }
        groups.push(("Scene and saves", entries));
    }
    groups.push(("Gameplay variables", gameplay));
    if let Scope::Button {
        document,
        project,
        layer,
    } = scope
    {
        let pages = document
            .named_pages()
            .filter(|page| *page != layer)
            .map(|page| Entry::intent(Intent::OpenPage { page }))
            .collect();
        groups.push(("Pages", pages));
        if SceneUiAction::Quit.available_on(layer) {
            let scenes = project.scenes.iter().filter_map(scene_start).collect();
            groups.push(("Start a scene", scenes));
        }
    }
    groups
}

fn menu_actions(scene: &Scene, layer: Layer) -> Vec<Entry> {
    let options: &[Intent] = match layer {
        Layer::Hud => &[Intent::Pause],
        Layer::Pause => &[Intent::Resume, Intent::OpenSettings],
        Layer::Settings => &[
            Intent::AcceptSettings,
            Intent::CancelSettings,
            Intent::OpenConfirm,
        ],
        Layer::Confirm => &[Intent::Confirm, Intent::CancelConfirm],
        Layer::Named(_) => &[Intent::Back, Intent::OpenSettings],
    };
    let mut entries: Vec<_> = options.iter().cloned().map(Entry::intent).collect();
    if scene
        .player_controls()
        .is_some_and(|controls| controls.page == layer)
    {
        entries.extend(["controls/capture", "controls/reset"].map(|action| {
            let id = known_action(action);
            Entry::host(host_action_label(&id), id)
        }));
    }
    if let Some(action) = match layer {
        Layer::Settings => Some("settings/apply"),
        Layer::Confirm => Some("settings/keep"),
        _ => None,
    } {
        entries.push(Entry::choice(
            "Named action",
            Choice::Named(known_action(action)),
        ));
    }
    entries
}

fn scene_start(target: &Scene) -> Option<Entry> {
    let id = AssetId::parse(format!("scene/start/{}", target.id)).ok()?;
    Some(Entry::host(scene_target_label(target), id))
}

fn known_action(id: &str) -> AssetId {
    AssetId::parse(id).expect("known action ID")
}
