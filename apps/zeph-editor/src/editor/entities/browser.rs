use std::path::Path;

use eframe::egui;
use zeph_asset::AssetId;
use zeph_render::editing::{EditCommand, ReparentMode};
use zeph_render::{EntityEditorState, EntityScene};

use super::EntityEditor;
use super::creation::{Availability, CatalogChoice, Preset};

mod pointer;
pub(in crate::editor) use pointer::DraggedEntity;
mod row;
mod spawned;
mod state;
#[cfg(test)]
mod tests;

use pointer::PointerFrame;
pub(super) use pointer::RowDrag;
use row::RowFrame;
pub(in crate::editor) use row::{
    hierarchy_disclosure, hierarchy_indent, hierarchy_row_height, selectable_hierarchy_row,
};
pub(in crate::editor) use spawned::SpawnedHierarchy;

enum RowAction {
    Select(String),
    Toggle(usize),
    AddChild {
        parent: String,
        choice: CatalogChoice,
    },
    BeginRename(String),
    Duplicate(String),
    Copy(String),
    SavePrefab(String),
    Delete(String),
    EndRename,
    Rename {
        entity: String,
        name: String,
    },
    SetEditorState {
        entity: String,
        state: EntityEditorState,
    },
    AttachScript {
        entity: String,
        asset: AssetId,
    },
    Reparent {
        entity: String,
        parent: Option<String>,
        mode: ReparentMode,
    },
}

enum Navigation {
    Entity,
    Spawned(usize),
    Widget(usize),
}

#[expect(
    clippy::large_enum_variant,
    reason = "Keep widget actions inline as they pass from the hierarchy to the editor"
)]
pub(in crate::editor) enum HierarchyAction {
    Edit(Box<EditCommand>),
    Create(Preset, Option<String>),
    Copy(String),
    SavePrefab(String),
    PasteAtRoot,
    SceneSettings,
    OpenAssets,
    SelectionChanged,
    CreateUiDocument,
    AttachScript { entity: String, asset: AssetId },
    Widget(crate::editor::ui_authoring::PanelAction),
}

#[derive(Default)]
pub(in crate::editor) struct HierarchyOptions<'a> {
    pub create_ui_document: bool,
    pub script_drop_root: Option<&'a Path>,
    pub spawned: Option<&'a mut SpawnedHierarchy>,
}

impl HierarchyAction {
    fn edit(command: EditCommand) -> Self {
        Self::Edit(Box::new(command))
    }

    fn from_catalog(choice: CatalogChoice, parent: Option<String>) -> Self {
        match choice {
            CatalogChoice::Create(preset) => Self::Create(preset, parent),
            CatalogChoice::OpenAssets => Self::OpenAssets,
        }
    }
}

pub(super) struct InlineRename {
    entity: String,
    original: String,
    name: String,
    focus: bool,
}

enum RenameEnd {
    Cancel,
    Blur,
    Confirm,
}

impl InlineRename {
    pub(super) fn matches(&self, tree: &super::Tree) -> bool {
        tree.index(&self.entity)
            .is_some_and(|node| !tree.is_locked(node) && tree.name(node) == self.original)
    }

    fn show(&mut self, ui: &mut egui::Ui, height: f32) -> Option<RenameEnd> {
        if !self.focus && ui.input(|input| input.key_pressed(egui::Key::Escape)) {
            return Some(RenameEnd::Cancel);
        }
        let enter = ui.input(|input| input.key_pressed(egui::Key::Enter));
        let response = ui.add_sized(
            [ui.available_width().max(0.0), height],
            egui::TextEdit::singleline(&mut self.name).char_limit(120),
        );
        if self.focus {
            self.focus = false;
            response.request_focus();
            if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), response.id) {
                state
                    .cursor
                    .set_char_range(Some(egui::text::CCursorRange::two(
                        egui::text::CCursor::new(0),
                        egui::text::CCursor::new(self.name.chars().count()),
                    )));
                state.store(ui.ctx(), response.id);
            }
            ui.ctx().request_repaint();
            return None;
        }
        (response.lost_focus() || !response.has_focus()).then_some(if enter {
            RenameEnd::Confirm
        } else {
            RenameEnd::Blur
        })
    }
}

impl EntityEditor {
    pub fn report_drop_error(ui: &egui::Ui, scene_id: &str, message: String) {
        let id = ui.make_persistent_id(("hierarchy-drop-error", scene_id));
        ui.data_mut(|data| data.insert_temp(id, message));
        ui.ctx().request_repaint();
    }

    pub fn hierarchy_focused(&self, ctx: &egui::Context) -> bool {
        self.hierarchy_focus
            .is_some_and(|id| ctx.memory(|memory| memory.has_focus(id)))
    }

    pub fn rename_focused_row(&mut self, ctx: &egui::Context) -> bool {
        if !self.hierarchy_focused(ctx) {
            return false;
        }
        let Some(entity) = self
            .selected()
            .filter(|id| self.tree.row_index(id).is_some())
            .map(str::to_owned)
        else {
            return false;
        };
        self.begin_rename(entity)
    }

    fn begin_rename(&mut self, entity: String) -> bool {
        let Some(node) = self
            .tree
            .index(&entity)
            .filter(|&node| !self.tree.is_locked(node))
        else {
            return false;
        };
        let name = self.tree.name(node).to_owned();
        self.rename = Some(InlineRename {
            entity,
            original: name.clone(),
            name,
            focus: true,
        });
        true
    }

    #[cfg(test)]
    pub fn browser(
        &mut self,
        ui: &mut egui::Ui,
        scene_id: &str,
        scene: &EntityScene,
        availability: Availability<'_>,
    ) -> Option<HierarchyAction> {
        self.browser_with_widgets(
            ui,
            scene_id,
            scene,
            Some(availability),
            None,
            HierarchyOptions::default(),
        )
    }

    pub(in crate::editor) fn browser_with_widgets(
        &mut self,
        ui: &mut egui::Ui,
        scene_id: &str,
        scene: &EntityScene,
        availability: Option<Availability<'_>>,
        mut widgets: Option<crate::editor::ui_authoring::HierarchyWidgets<'_>>,
        options: HierarchyOptions<'_>,
    ) -> Option<HierarchyAction> {
        #[cfg(test)]
        {
            self.rows_drawn = 0..0;
        }
        self.hierarchy_focus = None;
        self.ensure_scene(scene_id, scene);
        let mut spawned = options.spawned;
        let drag = self.hierarchy_drag.take();
        let mut pointer =
            availability.and_then(|_| PointerFrame::read(ui, drag, &self.tree.drag_scope));
        let mut paste_at_root = false;
        let controls = availability.map(|availability| ui
            .horizontal_wrapped(|ui| {
                let root = ui
                    .push_id(("hierarchy-root", scene_id), |ui| ui.button("Add root"))
                    .inner
                    .on_hover_text(
                        "Choose a root entity preset. Drop here to move an existing entity to the scene root.",
                    );
                root.context_menu(|ui| {
                    if ui.button("Paste at scene root").clicked() {
                        paste_at_root = true;
                        ui.close();
                    }
                });
                if let Some(frame) = &mut pointer {
                    frame.row(
                        root.rect.intersect(ui.clip_rect()),
                        None,
                        &self.tree.drag_scope,
                        false,
                    );
                }
                let selected = self.selected().map(str::to_owned);
                let child = ui
                    .add_enabled(selected.is_some(), egui::Button::new("Add child"));
                let root_choice = self.creation_catalog.show(ui, &root, None, availability);
                let child_choice =
                    self.creation_catalog.show(ui, &child, selected.as_deref(), availability);
                let widget_selected = widgets.as_ref().is_some_and(|widgets| widgets.has_selection());
                let reveal = ui
                    .add_enabled(selected.is_some() || widget_selected, egui::Button::new("Reveal"))
                    .clicked();
                if reveal && !widget_selected {
                    self.reveal_selected();
                }
                let settings = ui
                    .button("Scene Settings")
                    .clicked()
                    .then_some(HierarchyAction::SceneSettings);
                let widget = widgets.as_ref().and_then(|widgets| widgets.add_menu(ui))
                    .map(HierarchyAction::Widget);
                let ui_action = widget.or_else(|| {
                    (options.create_ui_document
                        && ui
                            .button("Attach UI…")
                            .on_hover_text("Create a UI document or share one from another scene")
                            .clicked())
                        .then_some(HierarchyAction::CreateUiDocument)
                });
                (root_choice.or(child_choice), settings, ui_action, reveal && widget_selected)
            })
            .inner);
        let (create, scene_settings, ui_action, reveal_widget) = controls.unwrap_or_default();
        if paste_at_root {
            return Some(HierarchyAction::PasteAtRoot);
        }
        if let Some((choice, parent)) = create {
            return Some(HierarchyAction::from_catalog(choice, parent));
        }
        if ui_action.is_some() {
            return ui_action;
        }
        let notice = ui.make_persistent_id(("hierarchy-drop-error", scene_id));
        if let Some(message) = ui.data(|data| data.get_temp::<String>(notice)) {
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(ui.visuals().error_fg_color, &message);
                if ui.small_button("Dismiss").clicked() {
                    ui.data_mut(|data| data.remove::<String>(notice));
                }
            });
        }

        if scene.entities.is_empty()
            && widgets.is_none()
            && spawned
                .as_ref()
                .is_none_or(|spawned| !spawned.has_entries())
        {
            ui.weak("No entities");
            return self
                .hierarchy_background(
                    ui,
                    ui.available_rect_before_wrap(),
                    scene_id,
                    availability,
                    None,
                )
                .or(scene_settings);
        }
        let filter_changed = ui
            .add(
                egui::TextEdit::singleline(self.tree.filter_mut())
                    .id_salt(("entity-filter", scene_id))
                    .hint_text(if widgets.is_some() {
                        "Filter hierarchy"
                    } else {
                        "Filter entities"
                    })
                    .desired_width(f32::INFINITY),
            )
            .changed();
        if filter_changed {
            self.tree.rebuild_rows();
        }
        let mut collapse_widgets = None;
        ui.add_enabled_ui(!self.tree.filtered(), |ui| {
            ui.horizontal_wrapped(|ui| {
                for (label, collapsed) in [("Expand all", false), ("Collapse all", true)] {
                    if ui
                        .button(label)
                        .on_disabled_hover_text("Clear the entity filter to change disclosure.")
                        .clicked()
                    {
                        self.tree.set_all_collapsed(collapsed);
                        collapse_widgets = Some(collapsed);
                        pointer = None;
                        if self
                            .rename
                            .as_ref()
                            .is_some_and(|rename| self.tree.row_index(&rename.entity).is_none())
                        {
                            self.rename = None;
                        }
                        ui.ctx().request_repaint();
                    }
                }
            });
        });
        if let Some(widgets) = widgets.as_mut() {
            if reveal_widget {
                self.tree.filter_mut().clear();
                self.tree.rebuild_rows();
                widgets.reveal(ui);
            } else {
                widgets.rebuild(ui, self.tree.filter_mut());
                if let Some(collapsed) = collapse_widgets {
                    widgets.set_all_collapsed(ui, collapsed);
                    widgets.rebuild(ui, self.tree.filter_mut());
                }
            }
        }
        if let Some(spawned) = &mut spawned {
            spawned.set_filter(self.tree.filter_mut());
            if let Some(collapsed) = collapse_widgets {
                spawned.set_all_collapsed(collapsed);
            }
        }
        let widget_rows = widgets.as_ref().map_or(0, |widgets| widgets.len());
        if self.tree.rows().is_empty()
            && widget_rows == 0
            && spawned.as_ref().is_none_or(|spawned| spawned.len() == 0)
        {
            ui.weak("No matching items");
            return self
                .hierarchy_background(
                    ui,
                    ui.available_rect_before_wrap(),
                    scene_id,
                    availability,
                    widgets.as_ref(),
                )
                .or(scene_settings);
        }

        let focus = ui.interact(
            ui.available_rect_before_wrap(),
            ui.make_persistent_id(("entity-tree-focus", scene_id)),
            egui::Sense::focusable_noninteractive(),
        );
        self.hierarchy_focus = ui.is_enabled().then_some(focus.id);
        let navigation = focus
            .has_focus()
            .then(|| {
                self.navigate(
                    ui,
                    &focus,
                    scene,
                    availability.and(widgets.as_ref()),
                    spawned.as_deref_mut(),
                )
            })
            .flatten();
        let selection_changed = matches!(
            navigation,
            Some(Navigation::Entity | Navigation::Spawned(_))
        );
        if let Some(spawned) = &mut spawned {
            match navigation {
                Some(Navigation::Spawned(index)) => {
                    self.clear_selection();
                    spawned.select(index);
                    ui.ctx().request_repaint();
                }
                Some(Navigation::Entity) => spawned.clear_selection(),
                _ => {}
            }
        }
        let widget_navigation = match navigation {
            Some(Navigation::Widget(index)) => Some(index),
            _ => None,
        };
        let entity_rows = self.tree.rows().len();
        let world_rows = entity_rows + spawned.as_ref().map_or(0, |spawned| spawned.len());
        let row_count = world_rows + widget_rows;
        let reveal = if let Some(Navigation::Spawned(index)) = navigation {
            Some(entity_rows + index)
        } else {
            widget_navigation
                .or_else(|| {
                    reveal_widget
                        .then(|| widgets.as_ref()?.active_index())
                        .flatten()
                })
                .map(|index| world_rows + index)
                .or_else(|| self.reveal.take().and_then(|id| self.tree.row_index(&id)))
        };
        let row_height = hierarchy_row_height(ui);
        let mut rename = self
            .rename
            .take()
            .filter(|_| availability.is_some() && ui.is_enabled());
        // Keep the scrollbar hit area clear of the row controls.
        ui.spacing_mut().scroll.floating = false;
        let mut scroll = egui::ScrollArea::vertical()
            .id_salt(("entity-tree", scene_id))
            .animated(false);
        if filter_changed {
            scroll = scroll.vertical_scroll_offset(0.0);
        }
        let output = scroll.show_rows(ui, row_height, row_count, |ui, visible| {
            if let Some(position) = reveal {
                let pitch = row_height + ui.spacing().item_spacing.y;
                let top = ui.max_rect().top() + (position as f32 - visible.start as f32) * pitch;
                let rect = egui::Rect::from_min_size(
                    egui::pos2(ui.max_rect().left(), top),
                    egui::vec2(0.0, row_height),
                );
                ui.scroll_to_rect(rect, None);
            }
            #[cfg(test)]
            let drawn = visible.clone();
            let mut action = None;
            let mut widget_action = None;
            let mut spawned_event = None;
            let mut frame = RowFrame {
                height: row_height,
                rename: &mut rename,
                pointer: pointer.as_mut(),
                paints: Vec::with_capacity(visible.len()),
                script_drop_root: options.script_drop_root,
            };
            for index in visible {
                if let Some(row) = self.tree.rows().get(index).copied() {
                    if let Some(event) = self.show_row(ui, scene, row, &mut frame, availability) {
                        action = Some(event);
                    }
                } else if index < world_rows {
                    if let Some(spawned) = &spawned {
                        spawned_event = spawned
                            .show_row(ui, index - entity_rows, row_height)
                            .or(spawned_event);
                    }
                } else if let Some(widgets) = &widgets {
                    if availability.is_some() {
                        widget_action = widgets.show_row(ui, index - world_rows).or(widget_action);
                    } else {
                        ui.add_enabled_ui(false, |ui| widgets.show_row(ui, index - world_rows));
                    }
                }
            }
            #[cfg(test)]
            {
                self.rows_drawn = drawn;
            }
            (action, frame.paints, widget_action, spawned_event)
        });
        let mut blank = focus.rect;
        blank.min.y = output.inner_rect.top() + output.content_size.y - output.state.offset.y;
        let (row_action, paints, widget_action, spawned_event) = output.inner;
        let spawned_selected = matches!(spawned_event, Some(spawned::RowEvent::Select(_)));
        if let (Some(spawned), Some(event)) = (&mut spawned, spawned_event) {
            focus.request_focus();
            ui.ctx().request_repaint();
            match event {
                spawned::RowEvent::Select(index) => {
                    self.clear_selection();
                    spawned.select(index);
                }
                spawned::RowEvent::Toggle(node) => spawned.toggle(node),
            }
        }
        self.rename = rename;
        let action = if let Some(frame) = pointer {
            let result = frame.finish(ui, &self.tree, scene_id, scene);
            self.hierarchy_drag = result.capture;
            if let Some(message) = result.rejected {
                Self::report_drop_error(ui, scene_id, message.to_owned());
            }
            if result.dragging {
                result.action
            } else {
                row_action
            }
        } else {
            row_action
        };
        match &action {
            Some(RowAction::Select(id)) => {
                if let Some(spawned) = &mut spawned {
                    spawned.clear_selection();
                }
                let modifiers = ui.input(|input| input.modifiers);
                self.select_row(scene, id, modifiers.command, modifiers.shift);
            }
            Some(RowAction::BeginRename(id)) => {
                self.select_row(scene, id, false, false);
                self.begin_rename(id.clone());
            }
            _ => {}
        }
        for row in paints {
            row.paint(self);
        }
        let selection_changed = spawned_selected
            || selection_changed
            || matches!(
                &action,
                Some(RowAction::Select(_) | RowAction::BeginRename(_))
            );
        if let Some(action) = action {
            focus.request_focus();
            match action {
                RowAction::Select(_) | RowAction::BeginRename(_) | RowAction::EndRename => {}
                RowAction::Toggle(node) => self.tree.toggle(node),
                RowAction::AddChild { parent, choice } => {
                    return Some(HierarchyAction::from_catalog(choice, Some(parent)));
                }
                RowAction::Rename { entity, name } => {
                    return Some(HierarchyAction::edit(EditCommand::RenameEntity {
                        scene: scene_id.to_owned(),
                        entity,
                        name,
                    }));
                }
                RowAction::Duplicate(entity) => {
                    return Some(HierarchyAction::edit(EditCommand::DuplicateEntities {
                        scene: scene_id.to_owned(),
                        entities: vec![entity],
                    }));
                }
                RowAction::Copy(entity) => return Some(HierarchyAction::Copy(entity)),
                RowAction::AttachScript { entity, asset } => {
                    return Some(HierarchyAction::AttachScript { entity, asset });
                }
                RowAction::SavePrefab(entity) => return Some(HierarchyAction::SavePrefab(entity)),
                RowAction::Delete(entity) => {
                    return Some(HierarchyAction::edit(EditCommand::DeleteEntity {
                        scene: scene_id.to_owned(),
                        entity,
                    }));
                }
                RowAction::SetEditorState { entity, state } => {
                    return Some(HierarchyAction::edit(EditCommand::SetEntityEditorState {
                        scene: scene_id.to_owned(),
                        entity,
                        state,
                    }));
                }
                RowAction::Reparent {
                    entity,
                    parent,
                    mode,
                } => {
                    ui.data_mut(|data| data.remove::<String>(notice));
                    return Some(HierarchyAction::edit(EditCommand::ReparentEntity {
                        scene: scene_id.to_owned(),
                        entity,
                        parent,
                        mode,
                    }));
                }
            }
            ui.ctx().request_repaint();
        }
        if let Some(widgets) = &widgets
            && let Some(action) =
                widget_action.or_else(|| widget_navigation.map(|index| widgets.selection(index)))
        {
            focus.request_focus();
            return Some(HierarchyAction::Widget(action));
        }
        self.hierarchy_background(ui, blank, scene_id, availability, widgets.as_ref())
            .or(scene_settings)
            .or(selection_changed.then_some(HierarchyAction::SelectionChanged))
    }

    fn hierarchy_background(
        &mut self,
        ui: &egui::Ui,
        bounds: egui::Rect,
        scene: &str,
        availability: Option<Availability<'_>>,
        widgets: Option<&crate::editor::ui_authoring::HierarchyWidgets<'_>>,
    ) -> Option<HierarchyAction> {
        let availability = availability?;
        let bounds = bounds.intersect(ui.clip_rect());
        if !bounds.is_positive() {
            return None;
        }
        let surface = ui.interact(
            bounds,
            ui.make_persistent_id(("empty-hierarchy", scene)),
            egui::Sense::click(),
        );
        let Some(widgets) = widgets else {
            return self
                .creation_catalog
                .context_menu(&surface, availability)
                .map(|choice| HierarchyAction::from_catalog(choice, None));
        };
        let opening = surface.secondary_clicked();
        let mode = surface.id.with("create-widget");
        egui::Popup::context_menu(&surface)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                let mut show_widgets =
                    !opening && ui.data(|data| data.get_temp(mode)).unwrap_or(false);
                let prior = show_widgets;
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut show_widgets, false, "Entity");
                    ui.selectable_value(&mut show_widgets, true, "UI control");
                });
                ui.data_mut(|data| data.insert_temp(mode, show_widgets));
                ui.separator();
                if show_widgets {
                    widgets.root_choices(ui).map(HierarchyAction::Widget)
                } else {
                    self.creation_catalog
                        .search(ui, opening || prior, availability)
                        .map(|choice| HierarchyAction::from_catalog(choice, None))
                }
            })
            .and_then(|popup| popup.inner)
    }

    fn navigate(
        &mut self,
        ui: &mut egui::Ui,
        focus: &egui::Response,
        scene: &EntityScene,
        widgets: Option<&crate::editor::ui_authoring::HierarchyWidgets<'_>>,
        spawned: Option<&mut SpawnedHierarchy>,
    ) -> Option<Navigation> {
        use egui::Key;

        ui.memory_mut(|memory| {
            memory.set_focus_lock_filter(
                focus.id,
                egui::EventFilter {
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    escape: true,
                    ..Default::default()
                },
            );
        });
        let modifiers = ui.input(|input| input.modifiers);
        if modifiers.alt || modifiers.command {
            return None;
        }
        let key = ui.input_mut(|input| {
            [
                Key::ArrowUp,
                Key::ArrowDown,
                Key::ArrowLeft,
                Key::ArrowRight,
                Key::Home,
                Key::End,
                Key::Escape,
            ]
            .into_iter()
            .find(|key| input.consume_key(modifiers, *key))
        });
        let key = key?;
        if key == Key::Escape {
            self.clear_selection();
            ui.ctx().request_repaint();
            return Some(Navigation::Entity);
        }

        let rows = self.tree.rows();
        let entity_rows = rows.len();
        let world_rows = entity_rows + spawned.as_ref().map_or(0, |spawned| spawned.len());
        let row_count = world_rows + widgets.map_or(0, |widgets| widgets.len());
        let active = widgets
            .and_then(|widgets| widgets.active_index())
            .map(|index| world_rows + index)
            .or_else(|| {
                spawned
                    .as_ref()?
                    .active_index()
                    .map(|index| entity_rows + index)
            })
            .or_else(|| self.selected().and_then(|id| self.tree.row_index(id)));
        let selectable = |&index: &usize| {
            rows.get(index)
                .is_none_or(|row| !self.tree.is_locked(row.node))
        };
        let position = match (key, active) {
            (Key::End, _) => (0..row_count).rev().find(selectable),
            (Key::Home, _) | (Key::ArrowUp | Key::ArrowDown, None) => {
                (0..row_count).find(selectable)
            }
            (Key::ArrowUp, Some(index)) => (0..index).rev().find(selectable),
            (Key::ArrowDown, Some(index)) => (index + 1..row_count).find(selectable),
            (Key::ArrowLeft | Key::ArrowRight, Some(index)) if index >= world_rows => widgets?
                .navigate_branch(ui, index - world_rows, key == Key::ArrowRight)
                .map(|widget| world_rows + widget),
            (Key::ArrowLeft | Key::ArrowRight, Some(index)) if index >= entity_rows => {
                ui.ctx().request_repaint();
                spawned?
                    .navigate_branch(index - entity_rows, key == Key::ArrowRight)
                    .map(|index| entity_rows + index)
            }
            (Key::ArrowLeft | Key::ArrowRight, Some(index)) => {
                let node = rows[index].node;
                let right = key == Key::ArrowRight;
                if !self.tree.filtered()
                    && self.tree.has_children(node)
                    && self.tree.is_collapsed(node) == right
                {
                    self.tree.toggle(node);
                    ui.ctx().request_repaint();
                    return None;
                }
                if right {
                    (index + 1..rows.len())
                        .take_while(|&child| rows[child].depth > rows[index].depth)
                        .find(|&child| {
                            rows[child].depth == rows[index].depth + 1 && selectable(&child)
                        })
                } else {
                    std::iter::successors(self.tree.parent(node), |&parent| {
                        self.tree.parent(parent)
                    })
                    .find(|&parent| !self.tree.is_locked(parent))
                    .and_then(|parent| self.tree.row_index(self.tree.id(parent)))
                }
            }
            _ => None,
        };
        let position = position?;
        if position >= world_rows {
            return Some(Navigation::Widget(position - world_rows));
        }
        if position >= entity_rows {
            return Some(Navigation::Spawned(position - entity_rows));
        }
        let id = self.tree.id(rows[position].node).to_owned();
        self.select_row(scene, &id, false, modifiers.shift);
        self.reveal_selected();
        ui.ctx().request_repaint();
        Some(Navigation::Entity)
    }
}
