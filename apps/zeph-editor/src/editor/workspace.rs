use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{Result, ensure};
use eframe::egui;
use egui_dock::{DockArea, Style, TabViewer};
use zeph_render::editing::EditSession;

use super::{
    Document, Editor, PANEL, VIEWPORT,
    actions::{
        APPLY_PLAY_POSITIONS, COPY, DUPLICATE, FIND, FRAME_SELECTION, PASTE, PLAY_PAUSE,
        PLAY_START, PLAY_STEP, PLAY_STOP, REDO, RENAME, RESTORE_DRAFT, SAVE, SAVE_COPY, UNDO,
        WRITE_DRAFT,
    },
    control::LiveControl,
    exporter::{Action as ExportAction, Exporter},
    layout::{Layout, Panel},
};

pub(super) mod documents;
mod exports;
mod recents;
pub(crate) use recents::default_state_directory;

pub(crate) struct EditorApp {
    pub(super) editor: Editor,
    pub(super) layout: Layout,
    pub(super) viewport_focused: bool,
    pub(super) exporter: Exporter,
    confirm_close: bool,
    allow_close: bool,
    control: Option<LiveControl>,
    document_dialog: Option<documents::Dialog>,
    recent_projects: recents::RecentProjects,
    close_after_export: bool,
}

impl EditorApp {
    pub fn new(
        context: &eframe::CreationContext<'_>,
        document: Document,
        session: EditSession,
        root: &Path,
        state_directory: Option<PathBuf>,
    ) -> Self {
        Self::from_editor(
            Editor::new(context, document, session, root),
            root,
            state_directory,
        )
    }

    pub(super) fn from_editor(
        mut editor: Editor,
        root: &Path,
        state_directory: Option<PathBuf>,
    ) -> Self {
        let (layout, error) = Layout::load(root);
        if let Some(error) = error {
            editor.error = Some(format!("Default layout restored: {error:#}"));
        }
        let mut app = Self {
            editor,
            layout,
            viewport_focused: false,
            exporter: Exporter::default(),
            confirm_close: false,
            allow_close: false,
            control: None,
            document_dialog: None,
            recent_projects: recents::RecentProjects::load(state_directory),
            close_after_export: false,
        };
        app.record_recent_project();
        app.sync_extension_panels();
        app
    }

    pub(super) fn sync_extension_panels(&mut self) {
        if !self.editor.extensions.has_panels() {
            self.layout.set_panel_visible(Panel::ExtensionTools, false);
        }
    }

    pub(super) fn ensure_panel_available(&self, panel: Panel) -> Result<()> {
        ensure!(
            panel != Panel::ExtensionTools || self.editor.extensions.has_panels(),
            "No enabled extension panels"
        );
        Ok(())
    }

    pub fn enable_stdio_control(&mut self, ctx: egui::Context) {
        self.control = Some(LiveControl::start(ctx));
    }

    fn profiler_visible(&self) -> bool {
        !self.viewport_focused
            && self.layout.panel_active(Panel::Profiler)
            && self.layout.panel_active(Panel::Viewport)
    }

    fn save_layout(&mut self) {
        match self.layout.save_if_changed() {
            Ok(changed) => {
                self.editor.status = if changed {
                    "Layout saved"
                } else {
                    "Layout unchanged"
                }
                .into();
                self.editor.error = None;
            }
            Err(error) => self.editor.error = Some(format!("Save layout: {error:#}")),
        }
    }
}

impl eframe::App for EditorApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.editor
            .suspend_play_audio(ctx.input(|input| input.viewport().minimized == Some(true)));
        if let Some(mut control) = self.control.take()
            && control.poll(self, ctx)
        {
            self.control = Some(control);
        }
        self.poll_export(ctx);
        if ctx.input(|input| !input.focused || input.viewport().minimized == Some(true)) {
            self.editor.cancel_inspector_gesture();
        }
        if ctx.input(|input| input.viewport().close_requested()) && !self.allow_close {
            self.editor.cancel_gesture();
            if self.exporter.is_busy() {
                self.exporter.cancel();
                self.close_after_export = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            } else if self.editor.session.is_dirty() {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                if ctx.input(|input| input.viewport().minimized == Some(true)) {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                }
                ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                self.confirm_close = true;
            }
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        if ui.input(|input| input.key_pressed(egui::Key::Escape)) {
            self.editor.terrain_tools.enabled = false;
        }
        self.editor.assets.poll();
        if self.editor.assets.is_busy() {
            ui.ctx().request_repaint_after(Duration::from_millis(50));
        }
        self.editor.validate_game_input_capture(
            ui.ctx(),
            (self.viewport_focused || self.layout.panel_active(Panel::Viewport))
                && self.document_dialog.is_none()
                && !self.confirm_close,
        );
        if let Err(error) = self.editor.drive_play(ui.ctx()) {
            self.editor.fail_play();
            self.editor.error = Some(format!("Play: {error:#}"));
        }
        egui::Panel::top("editor-menu")
            .frame(
                egui::Frame::new()
                    .fill(PANEL)
                    .inner_margin(egui::Margin::symmetric(8, 2)),
            )
            .show(ui, |ui| self.menu_bar(ui));
        egui::Panel::top("editor-toolbar")
            .frame(
                egui::Frame::new()
                    .fill(PANEL)
                    .inner_margin(egui::Margin::symmetric(12, 4)),
            )
            .show(ui, |ui| self.editor.project_header(ui));

        let minimized = ui.input(|input| input.viewport().minimized == Some(true));
        if minimized || !self.profiler_visible() {
            self.editor.sync_profiler_visibility(false);
        }
        self.editor
            .profiler
            .note_status(&self.editor.status, self.editor.error.as_deref());
        self.editor.entities.clear_hierarchy_focus();
        let mut tabs = EditorTabs {
            editor: &mut self.editor,
            exporter: &mut self.exporter,
            export_action: None,
            export_starts_allowed: !self.close_after_export && !self.confirm_close,
            viewport_drawn: false,
            inspector_drawn: false,
            profiler_drawn: false,
        };
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(VIEWPORT))
            .show(ui, |ui| {
                if self.viewport_focused {
                    egui::Frame::new().inner_margin(10).show(ui, |ui| {
                        tabs.viewport_drawn = show_viewport(ui, tabs.editor);
                    });
                } else {
                    let mut style = Style::from_egui(ui.style());
                    style.separator.width = 4.0;
                    style.separator.extra_interact_width = 8.0;
                    style.separator.extra = 95.0;
                    style.separator.color_idle = egui::Color32::from_rgb(37, 45, 59);
                    style.tab.tab_body.inner_margin = egui::Margin::same(9);
                    style.tab.tab_body.bg_fill = PANEL;
                    DockArea::new(&mut self.layout.docks)
                        .id(egui::Id::new("editor-docks"))
                        .style(style)
                        .show_leaf_close_all_buttons(false)
                        .show_leaf_collapse_buttons(false)
                        .show_inside(ui, &mut tabs);
                }
            });
        let viewport_drawn = tabs.viewport_drawn;
        let inspector_drawn = tabs.inspector_drawn;
        let profiler_drawn = tabs.profiler_drawn;
        if let Some(action) = tabs.export_action {
            self.dispatch_export_action(action);
        }
        self.sync_extension_panels();
        if !inspector_drawn {
            self.editor.cancel_inspector_gesture();
        }
        if !viewport_drawn {
            self.editor.cancel_viewport_gesture();
            self.editor.navigation.abandon_capture();
            self.editor.release_game_input();
        }
        let visible = self.profiler_visible();
        self.editor
            .sync_profiler_visibility(visible && viewport_drawn && profiler_drawn && !minimized);
        self.editor.poll_profiler(ui.ctx());
        // Another tab can apply an edit after the viewport was drawn.
        if viewport_drawn && self.editor.preview_pending {
            ui.ctx().request_repaint();
        } else if viewport_drawn && !minimized && self.editor.temporal_refinement > 0 {
            ui.ctx().request_repaint_after(Duration::from_millis(16));
        }
        if self.confirm_close {
            self.close_dialog(ui.ctx());
            return;
        }
        if self.document_dialog.is_some() {
            self.show_document_dialog(ui.ctx());
            return;
        }
        if self.editor.show_rebind_dialog(ui.ctx()) {
            return;
        }
        if self.editor.show_play_position_dialog(ui.ctx()) {
            return;
        }
        if self.editor.show_demo_conversion(ui.ctx()) {
            return;
        }
        if self.editor.show_component_migration(ui.ctx()) {
            return;
        }
        self.editor.handle_shortcut(ui.ctx());
        self.editor.action_palette(ui);
        self.editor.keymap.show(ui.ctx());
    }

    fn on_exit(&mut self) {
        if let Err(error) = self.layout.save_if_changed() {
            eprintln!("zeph-editor: save layout: {error:#}");
        }
    }
}

impl EditorApp {
    fn menu_bar(&mut self, ui: &mut egui::Ui) {
        egui::MenuBar::new().ui(ui, |ui| {
            ui.menu_button("File", |ui| {
                if ui.button("Open project…").clicked() {
                    self.start_document_dialog(documents::Operation::Open);
                    ui.close();
                }
                self.recent_projects_menu(ui);
                ui.separator();
                self.editor.action_button(ui, SAVE);
                if ui.button("Save As…").clicked() {
                    self.start_document_dialog(documents::Operation::SaveAs);
                    ui.close();
                }
                ui.menu_button("Save copy", |ui| {
                    ui.label("Manifest destination");
                    ui.text_edit_singleline(&mut self.editor.save_path);
                    self.editor.action_button(ui, SAVE_COPY);
                });
                self.editor.action_button(ui, super::actions::MIGRATE_COMPONENTS);
                ui.separator();
                self.editor.action_button(ui, WRITE_DRAFT);
                self.editor.action_button(ui, RESTORE_DRAFT);
                ui.separator();
                if ui.button("Export project…").clicked() {
                    if let Err(error) = self.layout.activate_panel(Panel::Export) {
                        self.editor.error = Some(format!("Open export: {error:#}"));
                    }
                    self.viewport_focused = false;
                    ui.close();
                }
            });
            ui.menu_button("Edit", |ui| {
                self.editor.action_button(ui, UNDO);
                self.editor.action_button(ui, REDO);
                ui.separator();
                self.editor.action_button(ui, COPY);
                self.editor.action_button(ui, PASTE);
                self.editor.action_button(ui, RENAME);
                self.editor.action_button(ui, DUPLICATE);
                if ui.button("Keyboard shortcuts").clicked() {
                    self.editor.keymap.open();
                    ui.close();
                }
            });
            ui.menu_button("View", |ui| {
                if ui
                    .selectable_label(self.viewport_focused, "Focus viewport")
                    .clicked()
                {
                    self.viewport_focused = !self.viewport_focused;
                    ui.close();
                }
                ui.menu_button("Panels", |ui| {
                    for panel in Panel::ALL {
                        if self.ensure_panel_available(panel).is_err() {
                            continue;
                        }
                        let visible = self.layout.panel_visible(panel);
                        if ui.selectable_label(visible, panel.label()).clicked() {
                            self.layout.set_panel_visible(panel, !visible);
                            self.viewport_focused = false;
                        }
                    }
                });
                if ui.button("Profiler").clicked() {
                    if let Err(error) = self.layout.activate_panel(Panel::Profiler) {
                        self.editor.error = Some(format!("Open profiler: {error:#}"));
                    }
                    self.viewport_focused = false;
                    ui.close();
                }
                ui.separator();
                self.editor.action_button(ui, FRAME_SELECTION);
                self.editor.navigation_menu(ui);
                let mut grid = self.editor.extensions.current().construction_grid;
                if ui
                    .checkbox(&mut grid, "Construction grid")
                    .on_hover_text("Show world axes and the move snap grid in Edit")
                    .changed()
                    && let Err(error) = self.editor.set_workspace_construction_grid(grid)
                {
                    self.editor.error = Some(format!("Construction grid: {error:#}"));
                }
                ui.menu_button("ASCII glyphs", |ui| {
                    use zeph_rhi::ascii::Source;
                    for (source, label) in [
                        (None, "Off"),
                        (Some(Source::Color), "Color"),
                        (Some(Source::Depth), "Depth"),
                    ] {
                        if ui.selectable_label(self.editor.ascii_source == source, label).clicked() {
                            self.editor.set_ascii_source(source);
                            ui.close();
                        }
                    }
                })
                .response
                .on_hover_text("ASCII pauses Temporal AA and motion vectors.");
                let mut motion_vectors = self.editor.motion_vectors;
                if ui
                    .checkbox(&mut motion_vectors, "Motion vectors")
                    .on_hover_text(
                        "Gray is stationary. Red and green show signed motion. Magenta marks rejected history.",
                    )
                    .changed()
                {
                    self.editor.set_motion_vectors(motion_vectors);
                }
                if ui.button("Restore default layout").clicked() {
                    self.layout.reset();
                    self.viewport_focused = false;
                    ui.close();
                }
                if ui.button("Save layout").clicked() {
                    self.save_layout();
                    ui.close();
                }
            });
            ui.menu_button("Scene", |ui| {
                for action in [PLAY_START, PLAY_PAUSE, PLAY_STEP, PLAY_STOP] {
                    self.editor.action_button(ui, action);
                }
                self.editor.action_button(ui, APPLY_PLAY_POSITIONS);
                self.editor
                    .action_button(ui, super::actions::PLAY_MUTE_AUDIO);
                ui.separator();
                self.editor.action_button(ui, "create_scene");
                self.editor.action_button(ui, super::actions::CONVERT_DEMO_GEOMETRY);
                self.editor
                    .action_button(ui, super::animation::CREATE_SKINNED_SCENE);
                self.editor.action_button(ui, "create_entity");
                self.editor.action_button(ui, "set_default_scene");
                self.editor.action_button(ui, "set_scene_title");
                self.editor.action_button(ui, "set_scene_background");
                self.editor.action_button(ui, "set_scene_projection");
                self.editor
                    .action_button(ui, super::lighting::SET_ENTITY_HDR);
                self.editor
                    .action_button(ui, super::lighting::SET_VISIBILITY_TRANSPARENCY);
                self.editor
                    .action_button(ui, super::lighting::SET_ALPHA_TO_COVERAGE);
                self.editor
                    .action_button(ui, super::material_sampling::SET_MATERIAL_ANISOTROPY);
                self.editor
                    .action_button(ui, super::lighting::SET_LOCAL_LIGHTS);
                self.editor
                    .action_button(ui, super::lighting::SET_SHADOW_CASCADES);
                self.editor.action_button(ui, super::lighting::SET_FOG);
                self.editor
                    .action_button(ui, super::lighting::SET_HEIGHT_FOG);
                self.editor.action_button(ui, super::lighting::SET_BLOOM);
                self.editor.action_button(ui, super::lighting::SET_GRADE);
                self.editor.action_button(ui, super::lighting::SET_AO);
                self.editor
                    .action_button(ui, super::character::SET_CHARACTER);
                self.editor.action_button(ui, super::board::SET_NAVIGATION);
                self.editor.action_button(ui, super::duel::SET_DUEL);
            });
            ui.menu_button("Tools", |ui| {
                self.editor.action_button(ui, FIND);
                for panel in [Panel::Preferences, Panel::ExtensionTools] {
                    if self.ensure_panel_available(panel).is_ok()
                        && ui.button(panel.label()).clicked()
                    {
                        if let Err(error) = self.layout.activate_panel(panel) {
                            self.editor.error = Some(format!("Open {}: {error:#}", panel.label()));
                        }
                        self.viewport_focused = false;
                        ui.close();
                    }
                }
                if ui.button("Runtime UI editor").clicked() {
                    if let Err(error) = self.layout.activate_panel(Panel::RuntimeUi) {
                        self.editor.error = Some(format!("Open runtime UI editor: {error:#}"));
                    } else if self
                        .editor
                        .session
                        .project()
                        .scene_index(Some(&self.editor.selected))
                        .is_ok_and(|index| {
                            self.editor.session.project().scenes[index].has_runtime_ui()
                        })
                        && !self.editor.play.active()
                        && let Err(error) = self.editor.open_ui_authoring()
                    {
                        self.editor.error = Some(format!("Preview: {error:#}"));
                    }
                    self.viewport_focused = false;
                    ui.close();
                }
                if ui.button("Input bindings").clicked() {
                    if let Err(error) = self.layout.activate_panel(Panel::Input) {
                        self.editor.error = Some(format!("Open input bindings: {error:#}"));
                    }
                    self.viewport_focused = false;
                    ui.close();
                }
            });
            ui.menu_button("Help", |ui| {
                ui.label("Click a visible entity to select it.");
                ui.label("Drag a handle to edit. Escape cancels the drag.");
                ui.label("Alt + drag orbits. Middle drag pans. The wheel dollies.");
                ui.label("Hold right mouse to look and fly with WASD, Q and E.");
            });
        });
    }

    fn close_dialog(&mut self, ctx: &egui::Context) {
        let response = egui::Modal::new(egui::Id::new("unsaved-document")).show(ctx, |ui| {
            ui.heading("Save changes before closing?");
            if let Some(error) = &self.editor.error {
                ui.colored_label(super::ERROR, error);
            }
            ui.horizontal(|ui| {
                if ui.button("Save and close").clicked() {
                    match self.editor.invoke_action(super::actions::SAVE, None) {
                        Ok(()) => self.allow_close = true,
                        Err(error) => self.editor.error = Some(format!("{error:#}")),
                    }
                }
                if ui.button("Discard changes").clicked() {
                    self.allow_close = true;
                }
                ui.button("Keep editing").clicked()
            })
            .inner
        });
        if self.allow_close {
            self.confirm_close = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        } else if response.inner || response.should_close() {
            self.confirm_close = false;
        }
    }
}

struct EditorTabs<'a> {
    editor: &'a mut Editor,
    exporter: &'a mut Exporter,
    export_action: Option<ExportAction>,
    export_starts_allowed: bool,
    viewport_drawn: bool,
    inspector_drawn: bool,
    profiler_drawn: bool,
}

impl TabViewer for EditorTabs<'_> {
    type Tab = Panel;

    fn id(&mut self, panel: &mut Panel) -> egui::Id {
        egui::Id::new(*panel)
    }

    fn title(&mut self, panel: &mut Panel) -> egui::WidgetText {
        panel.label().into()
    }

    fn allowed_in_windows(&self, _panel: &mut Panel) -> bool {
        false
    }

    fn scroll_bars(&self, _panel: &Panel) -> [bool; 2] {
        [false, false]
    }

    fn ui(&mut self, ui: &mut egui::Ui, panel: &mut Panel) {
        match panel {
            Panel::Viewport => self.viewport_drawn = show_viewport(ui, self.editor),
            Panel::Hierarchy => {
                ui.add_enabled_ui(!self.editor.play.active(), |ui| self.editor.hierarchy(ui));
            }
            Panel::Project => {
                ui.add_enabled_ui(!self.editor.play.active(), |ui| {
                    self.editor.project_browser(ui)
                });
            }
            Panel::Assets => {
                self.editor.animation_asset_action(ui);
                self.editor.assets.show(ui);
            }
            Panel::Prefabs => self.editor.prefab_browser(ui),
            Panel::Input => self.editor.input_panel(ui),
            Panel::RuntimeUi => self.editor.ui_authoring_panel(ui),
            Panel::Export => {
                let root = self.editor.document.as_ref().map(Document::root);
                let available = self.export_starts_allowed
                    && root.is_some()
                    && !self.editor.session.has_active_transaction();
                self.export_action = self.exporter.show(ui, available, root);
            }
            Panel::Inspector => {
                self.inspector_drawn = has_drawable_area(ui);
                if self.inspector_drawn {
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        self.editor.animation_event_log(ui);
                        ui.add_enabled_ui(!self.editor.play.active(), |ui| {
                            self.editor.inspector(ui)
                        });
                    });
                }
            }
            Panel::Console => {
                self.editor.diagnostics(ui);
            }
            Panel::Profiler => {
                self.profiler_drawn = has_drawable_area(ui);
                if self.profiler_drawn {
                    self.editor.profiler_panel(ui);
                }
            }
            Panel::Preferences => self.editor.preferences_panel(ui),
            Panel::ExtensionTools => self.editor.extension_panels(ui),
        }
    }
}

fn show_viewport(ui: &mut egui::Ui, editor: &mut Editor) -> bool {
    if !has_drawable_area(ui) {
        return false;
    }
    editor.scene_tab_bar(ui);
    editor.viewport(ui);
    true
}

fn has_drawable_area(ui: &egui::Ui) -> bool {
    let rect = ui.clip_rect().intersect(ui.available_rect_before_wrap());
    ui.is_visible() && rect.width() >= 1.0 && rect.height() >= 1.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Modifiers, PointerButton, Pos2, RawInput, Rect, vec2};
    use egui_dock::{DockState, NodeIndex};

    struct TestTabs;

    impl TabViewer for TestTabs {
        type Tab = Panel;

        fn id(&mut self, panel: &mut Panel) -> egui::Id {
            egui::Id::new(*panel)
        }

        fn title(&mut self, panel: &mut Panel) -> egui::WidgetText {
            panel.label().into()
        }

        fn ui(&mut self, _ui: &mut egui::Ui, _panel: &mut Panel) {}

        fn allowed_in_windows(&self, _panel: &mut Panel) -> bool {
            false
        }
    }

    #[test]
    fn dock_tab_pointer_drop_joins_an_existing_group() {
        let context = egui::Context::default();
        let mut docks = DockState::new(vec![Panel::Project]);
        docks
            .main_surface_mut()
            .split_below(NodeIndex::root(), 0.5, vec![Panel::Hierarchy]);
        let mut time = 0.0;
        let mut frame = |docks: &mut DockState<Panel>, events| {
            time += 1.0 / 30.0;
            let _ = context.run_ui(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 720.0))),
                    time: Some(time),
                    events,
                    ..Default::default()
                },
                |ui| {
                    egui::CentralPanel::default().show(ui, |ui| {
                        DockArea::new(docks)
                            .id(egui::Id::new("editor-docks"))
                            .show_inside(ui, &mut TestTabs);
                    });
                },
            );
        };
        frame(&mut docks, vec![]);
        let project = docks.find_tab(&Panel::Project).unwrap().node_path().node;
        let hierarchy = docks.find_tab(&Panel::Hierarchy).unwrap().node_path().node;
        let first = docks.main_surface()[hierarchy].rect().unwrap().min + vec2(28.0, 12.0);
        let target = docks.main_surface()[project].rect().unwrap().min + vec2(120.0, 12.0);
        let button = |pos, pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        frame(&mut docks, vec![Event::PointerMoved(first)]);
        frame(&mut docks, vec![button(first, true)]);
        frame(
            &mut docks,
            vec![Event::PointerMoved(first + vec2(25.0, 0.0))],
        );
        frame(&mut docks, vec![Event::PointerMoved(target)]);
        frame(&mut docks, vec![]);
        frame(&mut docks, vec![button(target, false)]);
        frame(&mut docks, vec![]);

        let project = docks.find_tab(&Panel::Project).unwrap().node_path();
        let hierarchy = docks.find_tab(&Panel::Hierarchy).unwrap().node_path();
        assert_eq!(project, hierarchy);
    }
}
