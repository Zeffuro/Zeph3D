use std::{collections::HashMap, ops::Range, path::Path};

use eframe::egui;
use zeph_asset::AssetId;
use zeph_render::editing::{EditCommand, ReparentMode};
use zeph_render::{EntityEditorState, EntityScene, Scene};

use super::EntityEditor;
use super::creation::{Availability, CatalogChoice, Preset};
use crate::editor::ui_authoring::HierarchyReveal;

mod icons;
mod pointer;
pub(in crate::editor) use pointer::DraggedEntity;
mod row;
mod scroll;
mod spawned;
mod state;
#[cfg(test)]
mod tests;
mod toolbar;

use pointer::PointerFrame;
pub(super) use pointer::RowDrag;
use row::RowFrame;
pub(in crate::editor) use row::{
    hierarchy_disclosure, hierarchy_indent, hierarchy_row_height, hierarchy_row_menu,
    selectable_hierarchy_row,
};
pub(in crate::editor) use scroll::hierarchy_scroll;
pub(in crate::editor) use spawned::SpawnedHierarchy;
use toolbar::{ToolbarContext, ToolbarResult};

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
    Widget { index: usize, activate: bool },
}

enum HierarchyRow {
    Entity(usize),
    Spawned(usize),
    Widget(usize),
}

struct HierarchyRows {
    entities: Range<usize>,
    spawned: Range<usize>,
    widgets: Range<usize>,
}

impl HierarchyRows {
    fn new(entities: usize, spawned: usize, widgets: usize) -> Self {
        let widget_start = entities + spawned;
        Self {
            entities: 0..entities,
            spawned: entities..widget_start,
            widgets: widget_start..widget_start + widgets,
        }
    }

    fn len(&self) -> usize {
        self.widgets.end
    }

    fn row(&self, position: usize) -> HierarchyRow {
        if self.entities.contains(&position) {
            HierarchyRow::Entity(position - self.entities.start)
        } else if self.spawned.contains(&position) {
            HierarchyRow::Spawned(position - self.spawned.start)
        } else {
            debug_assert!(self.widgets.contains(&position));
            HierarchyRow::Widget(position - self.widgets.start)
        }
    }

    fn position(&self, row: HierarchyRow) -> usize {
        match row {
            HierarchyRow::Entity(index) => self.entities.start + index,
            HierarchyRow::Spawned(index) => self.spawned.start + index,
            HierarchyRow::Widget(index) => self.widgets.start + index,
        }
    }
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
    pub reveal_ui_page: Option<HierarchyReveal>,
    pub script_drop_root: Option<&'a Path>,
    pub spawned: Option<&'a mut SpawnedHierarchy>,
    pub definition: Option<&'a Scene>,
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
        let empty = scene.entities.is_empty()
            && widgets.is_none()
            && spawned
                .as_ref()
                .is_none_or(|spawned| !spawned.has_entries());
        let notice = ui.make_persistent_id(("hierarchy-drop-error", scene_id));
        let ToolbarResult {
            action,
            collapse,
            filter_changed,
            reveal_widget,
        } = self.hierarchy_toolbar(
            ui,
            ToolbarContext {
                scene_id,
                availability,
                widgets: widgets.as_ref(),
                create_ui_document: options.create_ui_document,
                empty,
                notice,
            },
            pointer.as_mut(),
        );
        let reveal_widget = if reveal_widget {
            Some(HierarchyReveal::Unfiltered)
        } else {
            options.reveal_ui_page
        };
        let scene_settings = match action {
            Some(action @ HierarchyAction::SceneSettings) => Some(action),
            Some(action) => return Some(action),
            None => None,
        };
        if empty {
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
        if let Some(collapsed) = collapse {
            self.tree.set_all_collapsed(collapsed);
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
        if let Some(widgets) = widgets.as_mut() {
            if let Some(reveal) = reveal_widget {
                let filter = if reveal == HierarchyReveal::Selection {
                    self.tree.filter_mut().as_str()
                } else {
                    ""
                };
                if !widgets.reveal(ui, filter) && !self.tree.filter_mut().is_empty() {
                    self.tree.filter_mut().clear();
                    self.tree.rebuild_rows();
                }
            } else {
                widgets.rebuild(ui, self.tree.filter_mut());
                if let Some(collapsed) = collapse {
                    widgets.set_all_collapsed(ui, collapsed);
                    widgets.rebuild(ui, self.tree.filter_mut());
                }
            }
        }
        if let Some(spawned) = &mut spawned {
            spawned.set_filter(self.tree.filter_mut());
            if let Some(collapsed) = collapse {
                spawned.set_all_collapsed(collapsed);
            }
        }
        let widget_rows = widgets.as_ref().map_or(0, |widgets| widgets.len());
        let row_layout = |entities, spawned: Option<&SpawnedHierarchy>| {
            HierarchyRows::new(
                entities,
                spawned.map_or(0, SpawnedHierarchy::len),
                widget_rows,
            )
        };
        let layout = row_layout(self.tree.rows().len(), spawned.as_deref());
        if layout.len() == 0 {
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

        let row_height = hierarchy_row_height(ui);
        let body = ui.available_rect_before_wrap().intersect(ui.clip_rect());
        let pixel = 1.0 / ui.pixels_per_point();
        let row_bottom = (body.top() + row_height + pixel).min(ui.clip_rect().bottom() - pixel);
        if body.height() < row_height && row_bottom > body.bottom() {
            // Use the dock's spare padding when it gives the tree room for a row.
            ui.expand_to_include_rect(egui::Rect::from_min_max(
                body.min,
                egui::pos2(body.right(), row_bottom),
            ));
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
                    &layout,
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
        let layout = row_layout(self.tree.rows().len(), spawned.as_deref());
        let reveal = match navigation {
            Some(Navigation::Spawned(index)) => Some(HierarchyRow::Spawned(index)),
            Some(Navigation::Widget { index, .. }) => Some(HierarchyRow::Widget(index)),
            _ if reveal_widget.is_some() && widget_rows > 0 => {
                let active = widgets.as_ref().and_then(|widgets| widgets.active_index());
                Some(HierarchyRow::Widget(active.unwrap_or(0)))
            }
            _ => self
                .reveal
                .take()
                .and_then(|id| self.tree.row_index(&id))
                .map(HierarchyRow::Entity),
        }
        .map(|row| layout.position(row));
        let mut rename = self
            .rename
            .take()
            .filter(|_| availability.is_some() && ui.is_enabled());
        // Keep the scrollbar hit area clear of the row controls.
        ui.spacing_mut().scroll.floating = false;
        let scroll_id = egui::IdSalt::new(("entity-tree", scene_id));
        let selected = widgets
            .as_ref()
            .and_then(|widgets| widgets.scroll_selection())
            .map(|(key, index)| (key, layout.position(HierarchyRow::Widget(index))))
            .or_else(|| {
                let spawned = spawned.as_ref()?;
                let index = spawned.active_index()?;
                let key = ui.make_persistent_id(("spawned", spawned.selected()?.entity));
                Some((key, layout.position(HierarchyRow::Spawned(index))))
            })
            .or_else(|| {
                let id = self.selected()?;
                Some((
                    ui.make_persistent_id(("entity", id)),
                    self.tree.row_index(id)?,
                ))
            });
        let scroll = hierarchy_scroll(
            ui,
            scroll_id,
            layout.len(),
            selected,
            reveal,
            filter_changed,
        );
        let character_colliders: HashMap<_, _> = scene
            .character
            .iter()
            .flat_map(|character| &character.colliders)
            .map(|collider| (collider.entity.as_str(), collider.trigger))
            .collect();
        let output = scroll.show_rows(ui, row_height, layout.len(), |ui, visible| {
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
                definition: options.definition,
                character_colliders: &character_colliders,
            };
            for index in visible {
                match layout.row(index) {
                    HierarchyRow::Entity(index) => {
                        let row = self.tree.rows()[index];
                        if let Some(event) = self.show_row(ui, scene, row, &mut frame, availability)
                        {
                            action = Some(event);
                        }
                    }
                    HierarchyRow::Spawned(index) => {
                        if let Some(spawned) = &spawned {
                            spawned_event =
                                spawned.show_row(ui, index, row_height).or(spawned_event);
                        }
                    }
                    HierarchyRow::Widget(index) => {
                        if let Some(widgets) = &widgets {
                            if availability.is_some() {
                                widget_action = widgets
                                    .show_row(ui, index, focus.has_focus())
                                    .or(widget_action);
                            } else {
                                ui.add_enabled_ui(false, |ui| widgets.show_row(ui, index, false));
                            }
                        }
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
        let widget_action = widget_action.or_else(|| match navigation {
            Some(Navigation::Widget { index, activate }) => {
                widgets.as_ref()?.selection(ui, index, activate)
            }
            _ => None,
        });
        if let Some(action) = widget_action {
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
        layout: &HierarchyRows,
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
        let Some(key) = key else {
            let widgets = widgets.filter(|widgets| widgets.is_document_tree())?;
            if !ui.input(|input| input.key_pressed(Key::Enter)) {
                return None;
            }
            let index = widgets.active_index()?;
            return ui
                .input_mut(|input| input.consume_key(modifiers, Key::Enter))
                .then_some(Navigation::Widget {
                    index,
                    activate: true,
                });
        };
        if key == Key::Escape {
            if egui::Popup::is_any_open(ui.ctx()) {
                egui::Popup::close_all(ui.ctx());
                ui.ctx().request_repaint();
                return None;
            }
            self.clear_selection();
            ui.ctx().request_repaint();
            return Some(Navigation::Entity);
        }

        let rows = self.tree.rows();
        let active = widgets
            .and_then(|widgets| widgets.active_index())
            .map(HierarchyRow::Widget)
            .or_else(|| spawned.as_ref()?.active_index().map(HierarchyRow::Spawned))
            .or_else(|| {
                self.selected()
                    .and_then(|id| self.tree.row_index(id))
                    .map(HierarchyRow::Entity)
            });
        let entity_selectable = |index: usize| !self.tree.is_locked(rows[index].node);
        let selectable = |&position: &usize| match layout.row(position) {
            HierarchyRow::Entity(index) => entity_selectable(index),
            HierarchyRow::Spawned(_) => true,
            HierarchyRow::Widget(_) => widgets.is_some(),
        };
        let position = match (key, active) {
            (Key::End, _) => (0..layout.len()).rev().find(selectable),
            (Key::Home, _) | (Key::ArrowUp | Key::ArrowDown, None) => {
                (0..layout.len()).find(selectable)
            }
            (Key::ArrowUp, Some(row)) => (0..layout.position(row)).rev().find(selectable),
            (Key::ArrowDown, Some(row)) => {
                (layout.position(row) + 1..layout.len()).find(selectable)
            }
            (Key::ArrowLeft | Key::ArrowRight, Some(HierarchyRow::Widget(index))) => widgets?
                .navigate_branch(ui, index, key == Key::ArrowRight)
                .map(|index| layout.position(HierarchyRow::Widget(index))),
            (Key::ArrowLeft | Key::ArrowRight, Some(HierarchyRow::Spawned(index))) => {
                ui.ctx().request_repaint();
                spawned?
                    .navigate_branch(index, key == Key::ArrowRight)
                    .map(|index| layout.position(HierarchyRow::Spawned(index)))
            }
            (Key::ArrowLeft | Key::ArrowRight, Some(HierarchyRow::Entity(index))) => {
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
                            rows[child].depth == rows[index].depth + 1 && entity_selectable(child)
                        })
                } else {
                    std::iter::successors(self.tree.parent(node), |&parent| {
                        self.tree.parent(parent)
                    })
                    .find(|&parent| !self.tree.is_locked(parent))
                    .and_then(|parent| self.tree.row_index(self.tree.id(parent)))
                }
                .map(|index| layout.position(HierarchyRow::Entity(index)))
            }
            _ => None,
        }?;
        match layout.row(position) {
            HierarchyRow::Widget(index) => Some(Navigation::Widget {
                index,
                activate: false,
            }),
            HierarchyRow::Spawned(index) => Some(Navigation::Spawned(index)),
            HierarchyRow::Entity(index) => {
                let id = self.tree.id(rows[index].node).to_owned();
                self.select_row(scene, &id, false, modifiers.shift);
                self.reveal_selected();
                ui.ctx().request_repaint();
                Some(Navigation::Entity)
            }
        }
    }
}
