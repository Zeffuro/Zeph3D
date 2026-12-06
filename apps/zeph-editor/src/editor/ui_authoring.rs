use std::collections::BTreeMap;

use anyhow::{Context, Result, ensure};
use eframe::egui;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use zeph_asset::AssetId;
use zeph_render::editing::{EditCommand, EditSession, RuntimeUiEdit};
use zeph_render::{GameplayVisibilityBinding, HudGameplayLabelBinding, RuntimeUiMode, Scene};
use zeph_rhi::Extent;
use zeph_ui::{Document, Intent, Layer, Node, PreviewScrollState, WidgetBranch, WidgetId};

use super::actions::SET_SCRIPT_WIDGET;
use super::{Editor, assets::AssetPicker};
use crate::preview::SIZE;

pub(super) mod attachment;
mod button_appearance;
mod button_appearance_audio;
mod canvas;
mod canvas_view;
mod design_scroll;
mod design_toolbar;
mod document_settings;
mod gameplay_binding;
mod hierarchy;
pub(super) use hierarchy::{
    HierarchyReveal, Widgets as HierarchyWidgets,
    for_authoring_scene as authored_hierarchy_widgets, for_live_scene as live_hierarchy_widgets,
};
mod image;
mod inspector;
mod item_list;
mod navigation;
pub(super) use inspector::widget_kind;
mod pages;
mod panel;
pub(super) mod preview;
mod progress;
mod scaling;
mod script_name;
mod starter;
mod style_picker;
mod typography;

use preview::DesignPreview;
pub(super) use preview::PreviewSettings;
pub(super) use starter::default_document_name;

pub(super) const CREATE_RUNTIME_UI: &str = "create_runtime_ui";
pub(super) const LINK_RUNTIME_UI: &str = "link_runtime_ui";
pub(super) const SET_DEFAULT_RUNTIME_UI: &str = "set_default_runtime_ui";
pub(super) const SET_SCENE_RUNTIME_UI_MODE: &str = "set_scene_runtime_ui_mode";
pub(super) const SET_RUNTIME_UI_STARTUP_PAGE: &str = "set_runtime_ui_startup_page";
pub(super) const EDIT_RUNTIME_UI: &str = "edit_runtime_ui";
pub(super) const SET_HUD_GAMEPLAY_LABEL: &str = "set_hud_gameplay_label";
pub(super) const SET_WIDGET_GAMEPLAY_VISIBILITY: &str = "set_widget_gameplay_visibility";

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct WidgetSelection {
    pub document: AssetId,
    pub widget: WidgetId,
}

pub(super) fn next_widget_id(document: &Document) -> Option<WidgetId> {
    if document.nodes.len() >= zeph_ui::MAX_NODES {
        return None;
    }
    (1..=zeph_ui::MAX_NODES as WidgetId).find(|id| document.nodes.iter().all(|node| node.id != *id))
}

#[derive(Default)]
pub(super) struct Authoring {
    selection: Option<WidgetSelection>,
    document_focus: Option<hierarchy::DocumentFocus>,
    settings: Option<PreviewSettings>,
    initial_section_states: bool,
    focus_guides: bool,
    inspection: Option<Box<DesignPreview>>,
    scroll_offsets: BTreeMap<AssetId, BTreeMap<Layer, PreviewScrollState>>,
    scroll_drag: Option<design_scroll::ScrollDrag>,
    scroll_release_pending: bool,
    draft: Option<Draft>,
    show_widget_properties: bool,
    reveal_hierarchy_page: Option<HierarchyReveal>,
    reveal_document_section: Option<document_settings::DocumentSection>,
    property_filter: String,
    focus_text: bool,
    inspect_document: bool,
    gameplay_binding: gameplay_binding::Draft,
    script_name: script_name::Draft,
    canvas_drag: Option<canvas::Drag>,
    canvas_view: canvas_view::CanvasView,
    creation: Option<starter::Draft>,
    page: pages::Draft,
    image_picker: AssetPicker,
    font_picker: AssetPicker,
    button_sound_pickers: [AssetPicker; 3],
}

struct Draft {
    original: Node,
    value: Node,
    active_input: Option<egui::Id>,
    named_action: Option<String>,
    action_list: Option<inspector::ActionListDraft>,
    error: Option<String>,
}

impl Draft {
    fn dirty(&self) -> bool {
        !self.actions_complete() || !self.value.same_authored_values(&self.original)
    }

    fn actions_complete(&self) -> bool {
        self.named_action.is_none()
            && self
                .action_list
                .as_ref()
                .is_none_or(inspector::ActionListDraft::is_complete)
    }

    fn revert(&mut self) {
        self.value = self.original.clone();
        self.active_input = None;
        self.named_action = None;
        self.action_list = None;
        self.error = None;
    }
}

impl Authoring {
    fn retain_page_selection(&mut self, document: &Document, layer: Layer) {
        if self.selection.as_ref().is_some_and(|selection| {
            document
                .nodes
                .iter()
                .find(|node| node.id == selection.widget)
                .is_some_and(|node| effective_layer(document, node) != layer)
        }) {
            self.selection = None;
            self.draft = None;
            self.script_name = Default::default();
            self.show_widget_properties = false;
        }
    }

    pub fn invalidate(&mut self) {
        self.inspection = None;
        self.canvas_drag = None;
        self.abort_scroll_drag();
    }

    fn abort_scroll_drag(&mut self) {
        self.scroll_release_pending |= self.scroll_drag.take().is_some();
    }

    fn select(&mut self, document: &AssetId, node: Option<&Node>) {
        self.focus_text = false;
        let selection = node.map(|node| WidgetSelection {
            document: document.clone(),
            widget: node.id,
        });
        if selection != self.selection {
            self.script_name = Default::default();
        }
        self.selection = selection;
        self.show_widget_properties &= node.is_some();
        self.draft = node.map(|node| Draft {
            original: node.clone(),
            value: node.clone(),
            active_input: None,
            named_action: None,
            action_list: None,
            error: None,
        });
    }

    fn synchronize_selection(&mut self, current: Option<(&AssetId, &Document)>) {
        let Some((id, document)) = current else {
            self.selection = None;
            self.draft = None;
            self.script_name = Default::default();
            self.show_widget_properties = false;
            return;
        };
        let selected = self
            .selection
            .as_ref()
            .filter(|selection| &selection.document == id)
            .and_then(|selection| {
                document
                    .nodes
                    .iter()
                    .find(|node| node.id == selection.widget)
            });
        let current = match (selected, self.draft.as_ref()) {
            (Some(node), Some(draft)) => node.same_authored_values(&draft.original),
            (None, None) => true,
            _ => false,
        };
        if !current {
            self.select(id, selected);
        }
    }
}

pub(super) fn document_for_scene<'a>(
    session: &'a EditSession,
    scene: &str,
) -> Option<(&'a AssetId, &'a Document)> {
    let (_, id, document) = attached_document(session, scene)?;
    Some((id, document))
}

fn attached_document<'a>(
    session: &'a EditSession,
    scene: &str,
) -> Option<(&'a Scene, &'a AssetId, &'a Document)> {
    let project = session.project();
    let index = project.scene_index(Some(scene)).ok()?;
    let scene = &project.scenes[index];
    let id = scene.runtime_ui_id()?;
    Some((scene, id, project.runtime_ui(id)?))
}

impl Editor {
    pub(super) fn use_scene_ui_startup_in_preview(&mut self) {
        if let Some(settings) = self.ui_authoring.settings
            && let Some((scene, _, document)) = attached_document(&self.session, &self.selected)
        {
            let layer = scene_startup_page(scene, document);
            self.ui_authoring.retain_page_selection(document, layer);
            self.change_ui_preview(Some(PreviewSettings { layer, ..settings }));
        }
    }

    pub(super) fn invalidate_ui_authoring(&mut self) {
        if let Some((scene, _, document)) = attached_document(&self.session, &self.selected)
            && let Some(settings) = self.ui_authoring.settings
            && !document.has_layer(settings.layer)
        {
            self.change_ui_preview(Some(PreviewSettings {
                layer: scene_startup_page(scene, document),
                ..settings
            }));
        }
        let project = self.session.project();
        self.ui_authoring.scroll_offsets.retain(|id, pages| {
            let Some(document) = project.runtime_ui(id) else {
                return false;
            };
            pages.retain(|_, offset| {
                offset.retain_document(document);
                !offset.is_empty()
            });
            !pages.is_empty()
        });
        self.ui_authoring.invalidate();
        self.ui_authoring
            .synchronize_selection(document_for_scene(&self.session, &self.selected));
    }

    pub(super) fn runtime_ui_preview(&self) -> Option<PreviewSettings> {
        if !self.play.active() && document_for_scene(&self.session, &self.selected).is_some() {
            self.ui_authoring.settings
        } else {
            None
        }
    }

    pub(super) fn ui_preview_scroll(&self) -> Option<&PreviewScrollState> {
        let settings = self.runtime_ui_preview()?;
        let (id, _) = document_for_scene(&self.session, &self.selected)?;
        self.ui_authoring.scroll_offset(id, settings.layer)
    }

    pub(super) fn ui_preview_text(&self) -> Option<(WidgetId, &str)> {
        self.runtime_ui_preview()?;
        let draft = self.ui_authoring.draft.as_ref()?;
        let text = draft.value.text.as_str();
        let (scene, _, document) = attached_document(&self.session, &self.selected)?;
        if text == draft.original.text
            || document
                .styled_node(&draft.original)
                .validate_caption(text)
                .is_err()
        {
            return None;
        }
        let widget = draft.original.id;
        if scene.hud_label_has_builtin_binding(widget) || scene.hud_gameplay_label(widget).is_some()
        {
            return None;
        }
        Some((widget, text))
    }

    pub(super) fn preview_extent(&self) -> Extent {
        if let Some(session) = self.play.session.as_ref() {
            return session.extent();
        }
        self.runtime_ui_preview()
            .map_or(SIZE, |settings| settings.extent())
    }

    pub(super) fn ui_progress_preview(&self) -> Option<(WidgetId, &zeph_ui::ProgressBar)> {
        let draft = self.ui_authoring.draft.as_ref()?;
        let zeph_ui::Widget::ProgressBar { bar } = &draft.value.kind else {
            return None;
        };
        self.runtime_ui_preview()?;
        (draft.value.kind != draft.original.kind && bar.validate().is_ok())
            .then_some((draft.value.id, bar.as_ref()))
    }

    pub(super) fn set_ui_preview(&mut self, settings: Option<PreviewSettings>) -> Result<()> {
        self.ensure_editing()?;
        if let Some(settings) = settings {
            let (_, document) = document_for_scene(&self.session, &self.selected)
                .context("This scene has no runtime UI")?;
            settings.validate()?;
            ensure!(
                document.has_layer(settings.layer),
                "Unknown Runtime UI page {}",
                settings.layer.as_str()
            );
            self.ui_authoring
                .retain_page_selection(document, settings.layer);
            if self
                .ui_authoring
                .settings
                .is_none_or(|current| current.layer != settings.layer)
            {
                self.ui_authoring.reveal_hierarchy_page = Some(HierarchyReveal::Unfiltered);
            }
        }
        self.ui_authoring.inspect_document = settings.is_some();
        if settings.is_none() {
            self.ui_authoring.creation = None;
        }
        if self.ui_authoring.settings.map(|current| current.layer)
            != settings.map(|current| current.layer)
        {
            self.ui_authoring.document_focus = None;
        }
        self.change_ui_preview(settings);
        Ok(())
    }

    fn change_ui_preview(&mut self, settings: Option<PreviewSettings>) {
        if self.ui_authoring.settings == settings {
            return;
        }
        if settings.is_some() {
            self.terrain_tools.enabled = false;
        }
        if self.ui_authoring.settings.map(PreviewSettings::extent)
            != settings.map(PreviewSettings::extent)
        {
            self.ui_authoring.canvas_view = canvas_view::CanvasView::default();
        }
        self.ui_authoring.settings = settings;
        #[cfg(target_os = "linux")]
        self.invalidate_wayland_file_drops();
        self.ui_authoring.invalidate();
        self.navigation.abandon_capture();
        self.preview_pending = true;
    }

    pub(super) fn ui_attachment(&self) -> Option<(AssetId, Option<Layer>)> {
        attached_document(&self.session, &self.selected)
            .map(|(scene, id, _)| (id.clone(), scene.runtime_ui_startup_page()))
    }

    pub(super) fn update_ui_attachment(
        &mut self,
        previous: Option<(AssetId, Option<Layer>)>,
        opens_ui: bool,
    ) -> bool {
        let attachment_changed = self.ui_attachment() != previous;
        if !opens_ui && !attachment_changed {
            return false;
        }
        #[cfg(target_os = "linux")]
        if attachment_changed {
            self.invalidate_wayland_file_drops();
        }
        self.ui_authoring.creation = None;
        if opens_ui || self.ui_design_active() {
            self.ui_authoring.inspect_document = true;
            if let Some((scene, _, document)) = attached_document(&self.session, &self.selected) {
                let settings = PreviewSettings {
                    layer: scene_startup_page(scene, document),
                    ..self.ui_authoring.settings.unwrap_or_default()
                };
                self.ui_authoring
                    .retain_page_selection(document, settings.layer);
                self.change_ui_preview(Some(settings));
            }
        }
        true
    }

    pub(super) fn open_ui_authoring(&mut self) -> Result<()> {
        let (scene, _, document) = attached_document(&self.session, &self.selected)
            .context("This scene has no runtime UI")?;
        self.set_ui_preview(Some(
            self.ui_authoring
                .settings
                .unwrap_or_else(|| startup_preview(scene_startup_page(scene, document))),
        ))
    }

    pub(super) fn ui_preview_section_defaults(&self) -> bool {
        self.ui_authoring.initial_section_states
    }

    pub(super) fn set_ui_preview_section_defaults(&mut self, authored: bool) -> Result<()> {
        self.ensure_editing()?;
        if self.ui_authoring.initial_section_states != authored {
            self.ui_authoring.initial_section_states = authored;
            self.ui_authoring.invalidate();
            self.preview_pending = true;
        }
        Ok(())
    }

    pub(super) fn set_ui_focus_guides(&mut self, visible: bool) {
        self.ui_authoring.focus_guides = visible;
    }

    pub(super) fn selected_ui_widget(&self) -> Option<&WidgetSelection> {
        self.ui_authoring.selection.as_ref()
    }

    pub(super) fn hierarchy_ui_page(&self) -> Option<Layer> {
        self.runtime_ui_preview()
            .map(|settings| settings.layer)
            .or_else(|| {
                let selection = self.selected_ui_widget()?;
                let (id, document) = document_for_scene(&self.session, &self.selected)?;
                if selection.document != *id {
                    return None;
                }
                let node = document
                    .nodes
                    .iter()
                    .find(|node| node.id == selection.widget)?;
                Some(effective_layer(document, node))
            })
    }

    pub(super) fn select_ui_widget(&mut self, selection: Option<WidgetSelection>) -> Result<()> {
        self.ensure_editing()?;
        let discard_preview = self.ui_authoring.selection != selection
            && (self.ui_preview_text().is_some() || self.ui_progress_preview().is_some());
        let Some(selection) = selection else {
            self.ui_authoring.selection = None;
            self.ui_authoring.document_focus = None;
            self.ui_authoring.draft = None;
            self.ui_authoring.script_name = Default::default();
            self.ui_authoring.show_widget_properties = false;
            self.preview_pending |= discard_preview;
            return Ok(());
        };
        let (id, document) = document_for_scene(&self.session, &self.selected)
            .context("This scene has no runtime UI")?;
        ensure!(
            selection.document == *id,
            "The widget is not in the active runtime UI document"
        );
        let node = document
            .nodes
            .iter()
            .find(|node| node.id == selection.widget)
            .context("The widget no longer exists")?;
        let layer = effective_layer(document, node);
        self.ui_authoring.document_focus = None;
        if self.ui_authoring.selection.as_ref() != Some(&selection) {
            self.ui_authoring.select(id, Some(node));
        }
        self.preview_pending |= discard_preview;
        self.ui_authoring.show_widget_properties = true;
        self.entities.clear_selection();
        if let Some(current) = self
            .runtime_ui_preview()
            .filter(|settings| settings.layer != layer)
        {
            self.set_ui_preview(Some(PreviewSettings { layer, ..current }))?;
        }
        Ok(())
    }

    pub(super) fn focus_runtime_ui_text(&mut self) {
        self.ui_authoring.property_filter = "text".into();
        self.ui_authoring.focus_text = true;
    }

    pub(super) fn inspect_ui_authoring(&mut self) -> Result<Value> {
        let current = attached_document(&self.session, &self.selected);
        self.ui_authoring
            .synchronize_selection(current.map(|(_, id, document)| (id, document)));
        let Some((scene, id, document)) = current else {
            return Ok(json!({"document": null, "selection": null, "preview": null}));
        };
        let state = &mut self.ui_authoring;
        let startup = scene_startup_page(scene, document);
        let preview = serde_json::to_value(state.preview(id, document, startup)?)?;
        Ok(json!({
            "document_id": id,
            "document": document,
            "startup_page": startup,
            "scene_startup_page": scene.runtime_ui_startup_page(),
            "selection": state.selection,
            "script_widget_name": state.selection.as_ref().and_then(|selection| {
                scene.script_widget_name(selection.widget)
            }),
            "preview_enabled": state.settings.is_some() && !self.play.active(),
            "initial_section_states": state.initial_section_states,
            "focus_guides": state.focus_guides,
            "preview": preview,
        }))
    }

    pub(super) fn pick_ui_widget(&mut self, position: [f32; 2]) -> Result<Value> {
        self.ensure_editing()?;
        let (scene, id, document) = attached_document(&self.session, &self.selected)
            .context("This scene has no runtime UI")?;
        let extent = self.preview_extent();
        ensure!(
            (0.0..extent.width as f32).contains(&position[0])
                && (0.0..extent.height as f32).contains(&position[1]),
            "Widget pick position is outside the preview",
        );
        let hit = self
            .ui_authoring
            .preview(id, document, scene_startup_page(scene, document))?
            .widget_at(position);
        let selection = hit.map(|widget| WidgetSelection {
            document: id.clone(),
            widget,
        });
        self.select_canvas_widget(selection)?;
        Ok(json!({"hit": hit, "selection": self.selected_ui_widget()}))
    }

    fn select_canvas_widget(&mut self, selection: Option<WidgetSelection>) -> Result<()> {
        let reveal = selection.is_some();
        self.select_ui_widget(selection)?;
        if reveal {
            self.ui_authoring.reveal_hierarchy_page = Some(HierarchyReveal::Selection);
        }
        Ok(())
    }

    pub(super) fn draw_ui_guides(&mut self, ui: &egui::Ui, rect: egui::Rect) {
        if self.runtime_ui_preview().is_none() {
            return;
        }
        let Some((scene, id, document)) = attached_document(&self.session, &self.selected) else {
            return;
        };
        let state = &mut self.ui_authoring;
        let selected = state.selection.as_ref().map(|selection| selection.widget);
        let show_focus = state.focus_guides;
        let show_handle = state.canvas_drag.is_none() && state.scroll_drag.is_none();
        if let Ok(inspection) = state.preview(id, document, scene_startup_page(scene, document)) {
            preview::paint_guides(ui, rect, inspection, selected, show_focus);
            if show_handle {
                canvas::paint_resize_handle(ui, rect, document, inspection, selected);
            }
        }
    }

    #[cfg(test)]
    pub(super) fn ui_authoring_panel(&mut self, ui: &mut egui::Ui) {
        self.draw_ui_authoring(ui, false);
    }

    pub(super) fn ui_authoring_inspector(&mut self, ui: &mut egui::Ui) {
        ui.visuals_mut().indent_has_left_vline = false;
        self.draw_ui_authoring(ui, true);
    }

    pub(super) fn ui_inspector_active(&self) -> bool {
        !self.play.active()
            && (self.selected_ui_widget().is_some()
                || self.entities.selected().is_none() && self.ui_design_active())
    }

    pub(super) fn ui_design_active(&self) -> bool {
        !self.play.active()
            && (self.ui_authoring.inspect_document || self.runtime_ui_preview().is_some())
    }

    pub(super) fn inspect_new_ui_document(&mut self) {
        if let Some(draft) = self
            .ui_authoring
            .creation
            .as_mut()
            .filter(|draft| draft.is_for(&self.selected))
        {
            draft.visible = true;
        } else {
            self.ui_authoring.creation = Some(starter::Draft::new(&self.selected));
        }
        self.ui_authoring.inspect_document = true;
    }

    pub(super) fn request_ui_inspector(ctx: &egui::Context) {
        ctx.data_mut(|data| data.insert_temp(egui::Id::new("inspect-runtime-ui"), true));
    }

    pub(super) fn take_ui_inspector_request(ctx: &egui::Context) -> bool {
        ctx.data_mut(|data| data.remove_temp(egui::Id::new("inspect-runtime-ui")))
            .unwrap_or(false)
    }

    fn draw_ui_authoring(&mut self, ui: &mut egui::Ui, in_inspector: bool) {
        if self
            .ui_authoring
            .creation
            .as_ref()
            .is_some_and(|draft| draft.visible && draft.is_for(&self.selected))
            && self.runtime_ui_creation_unavailable().is_none()
        {
            self.runtime_ui_starter_panel(ui);
            return;
        }
        let Some((scene, id, document)) = attached_document(&self.session, &self.selected) else {
            self.runtime_ui_starter_panel(ui);
            return;
        };
        let editable = !self.play.active() && !self.session.has_active_transaction();
        let preview_text = self
            .ui_preview_text()
            .map(|(id, text)| (id, text.to_owned()));
        let progress = self
            .ui_progress_preview()
            .map(|(id, bar)| (id, bar.clone()));
        let state = &mut self.ui_authoring;
        let assets = &self.assets;
        state.synchronize_selection(Some((id, document)));
        let document_id = id.clone();
        let action = ui
            .add_enabled_ui(editable, |ui| {
                state.panel(
                    ui,
                    scene,
                    id,
                    document,
                    assets,
                    self.session.project(),
                    in_inspector,
                )
            })
            .inner;
        let result = match action {
            Some(PanelAction::Preview(settings)) => self.set_ui_preview(settings),
            Some(PanelAction::SelectDocument) => {
                if self.finish_ui_widget_input(ui.ctx()) {
                    self.navigate_ui_document(navigation::Destination::Document)
                } else {
                    Ok(())
                }
            }
            Some(PanelAction::Select(widget)) => self.select_ui_widget(Some(WidgetSelection {
                document: document_id,
                widget,
            })),
            Some(PanelAction::Edit(RuntimeUiEdit::SetWidget { node })) => {
                self.apply_ui_widget(document_id, node);
                Ok(())
            }
            Some(PanelAction::Edit(operation)) => self.apply_ui_panel_edit(document_id, operation),
            Some(PanelAction::CopyWidgetBranch(widget)) => {
                self.copy_widget_branch_to_clipboard(ui.ctx(), document_id, widget)
            }
            Some(PanelAction::PasteWidgetBranch { page, parent }) => {
                self.request_widget_paste(ui.ctx(), document_id, page, parent);
                Ok(())
            }
            Some(PanelAction::AttachLocalUi) => {
                self.inspect_new_ui_document();
                Ok(())
            }
            Some(PanelAction::UseLocalOverride) => {
                if self.finish_ui_widget_input(ui.ctx()) {
                    self.invoke_action(
                        SET_SCENE_RUNTIME_UI_MODE,
                        Some(EditCommand::SetSceneRuntimeUiMode {
                            scene: self.selected.clone(),
                            mode: RuntimeUiMode::Override,
                        }),
                    )
                } else {
                    Ok(())
                }
            }
            Some(PanelAction::SceneStartup(page)) => self.invoke_action(
                SET_RUNTIME_UI_STARTUP_PAGE,
                Some(EditCommand::SetRuntimeUiStartupPage {
                    scene: self.selected.clone(),
                    page,
                }),
            ),
            Some(PanelAction::BindGameplay { widget, binding }) => self.invoke_action(
                SET_HUD_GAMEPLAY_LABEL,
                Some(EditCommand::SetHudGameplayLabel {
                    scene: self.selected.clone(),
                    widget,
                    binding,
                }),
            ),
            Some(PanelAction::BindVisibility { widget, binding }) => self.invoke_action(
                SET_WIDGET_GAMEPLAY_VISIBILITY,
                Some(EditCommand::SetWidgetGameplayVisibility {
                    scene: self.selected.clone(),
                    widget,
                    binding,
                }),
            ),
            Some(PanelAction::SetScriptName { widget, text }) => {
                self.apply_script_widget_name(widget, text)
            }
            Some(PanelAction::NavigateDocument(destination)) => {
                self.navigate_ui_document(destination)
            }
            None => Ok(()),
        };
        if let Err(error) = result {
            self.error = Some(format!("Runtime UI: {error:#}"));
        }
        let previous = preview_text.as_ref().map(|(id, text)| (*id, text.as_str()));
        if previous != self.ui_preview_text()
            || progress.as_ref().map(|(id, bar)| (*id, bar)) != self.ui_progress_preview()
        {
            self.preview_pending = true;
            ui.ctx().request_repaint();
        }
    }

    fn apply_ui_widget(&mut self, document: AssetId, node: Node) -> bool {
        if let Err(error) = self.apply_ui_panel_edit(document, RuntimeUiEdit::SetWidget { node }) {
            if let Some(draft) = self.ui_authoring.draft.as_mut() {
                draft.error = Some(format!("{error:#}"));
            }
            return false;
        }
        true
    }

    pub(super) fn finish_ui_widget_input(&mut self, ctx: &egui::Context) -> bool {
        if !self.finish_ui_node_input(ctx) {
            return false;
        }
        let Some((scene, document, _)) = attached_document(&self.session, &self.selected) else {
            return true;
        };
        let Some(selection) = &self.ui_authoring.selection else {
            return true;
        };
        let widget = selection.widget;
        self.ui_authoring.script_name.sync(scene, document, widget);
        match self.ui_authoring.script_name.take_text(ctx, true) {
            Ok(Some(text)) => self.apply_script_widget_name(widget, text).is_ok(),
            Ok(None) => true,
            Err(()) => false,
        }
    }

    fn apply_script_widget_name(&mut self, widget: WidgetId, text: String) -> Result<()> {
        let result = self.invoke_action(
            SET_SCRIPT_WIDGET,
            Some(EditCommand::SetScriptWidget {
                scene: self.selected.clone(),
                widget,
                name: (!text.is_empty()).then_some(text),
            }),
        );
        if let Err(error) = &result {
            self.ui_authoring
                .script_name
                .set_error(format!("{error:#}"));
        }
        result
    }

    fn finish_ui_node_input(&mut self, ctx: &egui::Context) -> bool {
        let Some(draft) = self.ui_authoring.draft.as_mut() else {
            return true;
        };
        if let Some(input) = draft.active_input.take() {
            ctx.memory_mut(|memory| memory.surrender_focus(input));
            ctx.data_mut(|data| data.remove::<String>(input));
        }
        if !draft.actions_complete() {
            return false;
        }
        if !draft.dirty() {
            return true;
        }
        let Some(selection) = &self.ui_authoring.selection else {
            return true;
        };
        let node = draft.value.clone();
        self.apply_ui_widget(selection.document.clone(), node)
    }

    pub(super) fn apply_ui_panel_edit(
        &mut self,
        document: AssetId,
        operation: RuntimeUiEdit,
    ) -> Result<()> {
        let inserting_branch = matches!(
            &operation,
            RuntimeUiEdit::DuplicateWidgetBranch { .. }
                | RuntimeUiEdit::PasteWidgetBranch { .. }
                | RuntimeUiEdit::InsertComponent { .. }
        );
        let selected = match &operation {
            RuntimeUiEdit::AddWidget { node } => Some(node.id),
            RuntimeUiEdit::ReorderWidget { widget, .. } => Some(*widget),
            _ if inserting_branch => Some(WidgetBranch::insertion_root(
                self.session
                    .project()
                    .runtime_ui(&document)
                    .context("This scene has no Runtime UI")?,
            )?),
            _ => None,
        };
        let page = match &operation {
            RuntimeUiEdit::AddPage { page } | RuntimeUiEdit::DuplicatePage { page, .. } => {
                Some(*page)
            }
            _ => None,
        };
        let reveal_properties =
            inserting_branch || matches!(&operation, RuntimeUiEdit::AddWidget { .. });
        let command = EditCommand::EditRuntimeUi {
            document: document.clone(),
            operation,
        };
        self.invoke_action(EDIT_RUNTIME_UI, Some(command))?;
        if let Some(widget) = selected {
            let show_properties = self.ui_authoring.show_widget_properties;
            self.select_ui_widget(Some(WidgetSelection { document, widget }))?;
            self.ui_authoring.show_widget_properties = show_properties || reveal_properties;
            if reveal_properties {
                self.ui_authoring.reveal_hierarchy_page = Some(HierarchyReveal::Unfiltered);
            }
        }
        if let Some(layer) = page {
            self.set_ui_preview(Some(PreviewSettings {
                layer,
                ..self.ui_authoring.settings.unwrap_or_default()
            }))?;
        }
        Ok(())
    }
}

#[expect(
    clippy::large_enum_variant,
    reason = "Keep widget edits inline on the immediate UI path"
)]
pub(super) enum PanelAction {
    Preview(Option<PreviewSettings>),
    SelectDocument,
    Select(WidgetId),
    NavigateDocument(navigation::Destination),
    Edit(RuntimeUiEdit),
    CopyWidgetBranch(WidgetId),
    PasteWidgetBranch {
        page: Layer,
        parent: Option<WidgetId>,
    },
    AttachLocalUi,
    UseLocalOverride,
    SceneStartup(Option<Layer>),
    BindGameplay {
        widget: WidgetId,
        binding: Option<HudGameplayLabelBinding>,
    },
    BindVisibility {
        widget: WidgetId,
        binding: Option<GameplayVisibilityBinding>,
    },
    SetScriptName {
        widget: WidgetId,
        text: String,
    },
}

fn scene_startup_page(scene: &Scene, document: &Document) -> Layer {
    scene
        .runtime_ui_startup_page()
        .unwrap_or(document.startup_layer)
}

fn startup_preview(startup: Layer) -> PreviewSettings {
    PreviewSettings {
        layer: startup,
        ..PreviewSettings::default()
    }
}

fn effective_layer<'a>(document: &'a Document, mut node: &'a Node) -> Layer {
    while let Some(parent) = node.parent
        && let Some(next) = document
            .nodes
            .iter()
            .find(|candidate| candidate.id == parent)
    {
        node = next;
    }
    node.layer.unwrap_or_default()
}

fn default_intent(layer: Layer) -> Intent {
    match layer {
        Layer::Hud => Intent::Pause,
        Layer::Pause => Intent::Resume,
        Layer::Settings => Intent::CancelSettings,
        Layer::Confirm => Intent::CancelConfirm,
        Layer::Named(_) => Intent::Back,
    }
}
