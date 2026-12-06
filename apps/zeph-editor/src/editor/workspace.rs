use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{Result, ensure};
use eframe::egui;
use egui_dock::{DockArea, NodePath, Style, TabViewer};
use zeph_render::editing::EditSession;

use super::{
    Document, Editor,
    actions::SAVE,
    control::LiveControl,
    exporter::{Action as ExportAction, Exporter},
    layout::{Layout, Panel},
    profiler::LogTarget,
    theme,
};

pub(super) mod documents;
mod edit_history;
mod exports;
mod git;
mod help;
mod menu;
#[cfg(test)]
mod prefab_drag_tests;
mod recents;
mod scene_run;
mod search;
mod source_control;
mod startup;
#[cfg(test)]
mod tests_workbench_modes;
pub(in crate::editor) mod tool_windows;
mod toolbar;
mod ui_design;
pub(crate) use recents::default_state_directory;
pub(super) use scene_run::SceneRunAction;
use scene_run::SceneRunDialog;
pub(super) use search::Mode as SearchMode;
pub(crate) use startup::LaunchApp;
use tool_windows::{Operation as WindowOperation, ToolWindows};

pub(crate) struct EditorApp {
    pub(super) editor: Editor,
    pub(super) layout: Layout,
    pub(super) viewport_focused: bool,
    pub(super) exporter: Exporter,
    pub(super) tool_windows: ToolWindows,
    source_control: source_control::SourceControl,
    help: help::Help,
    search: search::Search,
    confirm_close: bool,
    allow_close: bool,
    control: Option<LiveControl>,
    document_dialog: Option<documents::Dialog>,
    document_open: Option<documents::DocumentOpen>,
    project_viewport: Option<startup::ProjectActivity>,
    recent_projects: recents::RecentProjects,
    close_after_export: bool,
    return_to_projects: bool,
    scene_run_dialog: Option<SceneRunDialog>,
}

impl EditorApp {
    fn new(
        context: &egui::Context,
        render_state: Option<eframe::egui_wgpu::RenderState>,
        document: Document,
        session: EditSession,
        root: &Path,
        recent_projects: recents::RecentProjects,
    ) -> Self {
        Self::with_recent_projects(
            Editor::new(context, render_state, document, session, root),
            root,
            recent_projects,
        )
    }

    pub(super) fn from_editor(
        editor: Editor,
        root: &Path,
        state_directory: Option<PathBuf>,
    ) -> Self {
        Self::with_recent_projects(editor, root, recents::RecentProjects::load(state_directory))
    }

    fn with_recent_projects(
        mut editor: Editor,
        root: &Path,
        recent_projects: recents::RecentProjects,
    ) -> Self {
        editor.play.save_directory = recent_projects
            .state_directory()
            .map(|path| path.join("play-saves"));
        #[cfg(feature = "wasm")]
        editor.set_rust_state_directory(recent_projects.state_directory().map(Path::to_owned));
        editor.set_script_snippet_directory(recent_projects.state_directory());
        editor.load_scene_view(recent_projects.state_directory());
        editor.load_recovery(recent_projects.state_directory());
        let (layout, error) = Layout::load(root);
        if let Some(error) = error {
            editor.error = Some(format!("Default layout restored: {error:#}"));
        }
        let mut app = Self {
            editor,
            layout,
            viewport_focused: false,
            exporter: Exporter::default(),
            tool_windows: ToolWindows::default(),
            source_control: source_control::SourceControl::default(),
            help: help::Help::default(),
            search: search::Search::default(),
            confirm_close: false,
            allow_close: false,
            control: None,
            document_dialog: None,
            document_open: None,
            project_viewport: None,
            recent_projects,
            close_after_export: false,
            return_to_projects: false,
            scene_run_dialog: None,
        };
        app.record_recent_project();
        app.sync_extension_panels();
        app
    }

    pub(super) fn sync_extension_panels(&mut self) {
        self.editor.extensions.take_panel_sync();
        if !self.editor.extensions.has_shared_panels() {
            self.layout.set_panel_visible(Panel::ExtensionTools, false);
        }
        let unavailable: Vec<_> = self
            .layout
            .plugin_panels()
            .filter(|&id| self.editor.extensions.dock_label(id).is_none())
            .collect();
        for id in unavailable {
            self.layout.set_panel_visible(Panel::Plugin(id), false);
        }
    }

    pub(super) fn ensure_panel_available(&self, panel: Panel) -> Result<()> {
        match panel {
            Panel::ExtensionTools => ensure!(
                self.editor.extensions.has_shared_panels(),
                "No active plugins provide tools"
            ),
            Panel::Plugin(id) => ensure!(
                self.editor.extensions.dock_label(id).is_some(),
                "Plugin panel {} is unavailable",
                id.as_str()
            ),
            _ => {}
        }
        Ok(())
    }

    pub(super) fn open_console_target(&mut self, target: LogTarget) -> Result<()> {
        match target {
            LogTarget::Entity(location) => {
                self.editor.select_console_entity(location)?;
                self.activate_panel(Panel::Hierarchy)?;
                self.activate_panel(Panel::Inspector)
            }
            LogTarget::Script(source) => {
                self.editor.script_editor.open(&self.editor.assets, source)
            }
        }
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
        if self.document_open.is_none()
            && let Some(mut control) = self.control.take()
            && control.poll(self, ctx)
        {
            self.control = Some(control);
        }
        self.editor.sync_appearance(ctx);
        self.poll_export(ctx);
        if !ctx.input(super::viewport::viewport_input_available) {
            self.editor.cancel_game_camera_drag();
        }
        if ctx.input(|input| !input.focused || input.viewport().minimized == Some(true)) {
            self.editor.cancel_inspector_gesture();
            self.editor.cancel_viewport_gesture();
            self.editor.cancel_terrain_stroke();
            self.editor.navigation.abandon_capture();
        }
        if ctx.input(|input| input.viewport().close_requested()) {
            if self.document_open.take().is_some() {
                self.document_dialog = None;
            }
            self.editor.navigation.abandon_capture();
            if self.allow_close {
                return;
            }
            self.editor.cancel_gesture();
            if self.exporter.is_busy() {
                self.exporter.cancel();
                self.close_after_export = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            } else if self.has_unsaved_changes() {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                if ctx.input(|input| input.viewport().minimized == Some(true)) {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                }
                ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                self.confirm_close = true;
            }
        } else {
            self.poll_document_open(ctx);
        }
        if !self.allow_close && !self.return_to_projects {
            self.editor.update_recovery(ctx);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let revision = self.editor.session.revision();
        let editing = self.editor.session.has_active_transaction();
        self.draw_workbench(ui, frame);
        if !self.allow_close
            && !self.return_to_projects
            && !self.editor.session.has_active_transaction()
            && (editing || revision != self.editor.session.revision())
        {
            ui.ctx().request_repaint();
        }
    }

    fn on_exit(&mut self) {
        if let Err(error) = self.layout.save_if_changed() {
            eprintln!("zeph-editor: save layout: {error:#}");
        }
    }
}

impl EditorApp {
    fn draw_workbench(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        if ui.input(|input| input.viewport().close_requested())
            && (self.allow_close || (!self.has_unsaved_changes() && !self.close_after_export))
        {
            return;
        }
        #[cfg(windows)]
        self.editor.set_viewport_window(_frame);
        #[cfg(target_os = "linux")]
        super::assets::capture_x11_file_drop(ui.ctx(), _frame);
        if self.document_open.is_none() {
            self.open_dropped_project(ui.ctx());
        }
        if !self.confirm_close && self.show_project_opening(ui) {
            self.show_tool_windows(ui.ctx());
            return;
        }
        self.route_project_search_shortcut(ui.ctx());
        if !self.project_search_open() && ui.input(|input| input.key_pressed(egui::Key::Escape)) {
            self.editor.terrain_tools.enabled = false;
            self.editor.cancel_terrain_stroke();
        }
        if self.editor.poll_assets() {
            Editor::request_ui_inspector(ui.ctx());
        }
        #[cfg(feature = "wasm")]
        if self.editor.poll_rust_build(ui.ctx())
            && let Err(error) = self.layout.activate_panel(Panel::Viewport)
        {
            self.editor.error = Some(format!("Open viewport: {error:#}"));
        }
        if self.editor.assets.is_busy()
            || self.editor.assets.has_queued_file_drops()
            || self.editor.awaiting_cooked_refresh()
        {
            ui.ctx().request_repaint_after(Duration::from_millis(50));
        }
        self.editor.validate_game_input_capture(
            ui.ctx(),
            (self.viewport_focused || self.layout.panel_active(Panel::Viewport))
                && self.document_dialog.is_none()
                && !self.help.is_open()
                && !self.confirm_close,
        );
        let play_shortcut_used = !self.confirm_close
            && self.document_dialog.is_none()
            && self.scene_run_dialog.is_none()
            && !self.help.is_open()
            && !self.project_search_open()
            && self.editor.handle_play_shortcut_before_input(ui.ctx());
        if let Err(error) = self.editor.drive_play(ui.ctx()) {
            self.editor.fail_play();
            self.editor.error = Some(format!("Play: {error:#}"));
        }
        egui::Panel::top("editor-menu")
            .frame(
                egui::Frame::new()
                    .fill(theme::chrome(ui))
                    .inner_margin(egui::Margin::symmetric(8, 2)),
            )
            .show(ui, |ui| self.menu_bar(ui));
        if self.return_to_projects {
            return;
        }
        if !self.confirm_close && self.show_project_opening(ui) {
            self.show_tool_windows(ui.ctx());
            return;
        }
        if self.document_dialog.is_some() || self.confirm_close {
            self.editor.navigation.abandon_capture();
        }
        let show_error = egui::Panel::top("editor-toolbar")
            .frame(
                egui::Frame::new()
                    .fill(theme::chrome(ui))
                    .inner_margin(egui::Margin::symmetric(12, 4)),
            )
            .show(ui, |ui| self.workbench_toolbar(ui))
            .inner;
        if show_error {
            self.viewport_focused = false;
            if let Err(error) = self.layout.activate_panel(Panel::Console) {
                self.editor.error = Some(format!("Open Console: {error:#}"));
            }
        }

        let minimized = ui.input(|input| input.viewport().minimized == Some(true));
        if minimized || !self.profiler_visible() {
            self.editor.sync_profiler_visibility(false);
        }
        self.editor.note_console_status();
        self.editor.entities.clear_hierarchy_focus();
        super::dock_drag::begin(
            ui.ctx(),
            !minimized
                && !self.viewport_focused
                && self.document_dialog.is_none()
                && self.scene_run_dialog.is_none()
                && !self.help.is_open()
                && !self.confirm_close,
        );
        let mut tabs = EditorTabs {
            editor: &mut self.editor,
            exporter: &mut self.exporter,
            source_control: &mut self.source_control,
            export_action: None,
            export_starts_allowed: !self.close_after_export && !self.confirm_close,
            viewport_drawn: false,
            inspector_drawn: false,
            profiler_drawn: false,
            scene_opened: false,
            graph_assignment_started: false,
            hierarchy_panel: None,
            console_target: None,
            detach: None,
        };
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(ui.visuals().extreme_bg_color))
            .show(ui, |ui| {
                if self.viewport_focused {
                    egui::Frame::new()
                        .inner_margin(10)
                        .stroke(egui::Stroke::new(1.0, theme::accent(ui)))
                        .show(ui, |ui| {
                            tabs.viewport_drawn = show_viewport(ui, tabs.editor);
                        });
                } else {
                    let mut style = Style::from_egui(ui.style());
                    style.separator.width = theme::SPLITTER_WIDTH;
                    style.separator.extra_interact_width = 8.0;
                    style.separator.extra = 95.0;
                    style.separator.color_idle =
                        ui.visuals().widgets.noninteractive.bg_stroke.color;
                    style.tab.tab_body.inner_margin = egui::Margin::same(theme::DOCK_PADDING);
                    style.tab.tab_body.bg_fill = ui.visuals().panel_fill;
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
        let scene_opened = tabs.scene_opened;
        let hierarchy_panel = tabs.hierarchy_panel;
        let detach = tabs.detach;
        let open_git_panel = tabs.source_control.open_panel.take();
        let console_target = tabs.console_target.take();
        let export_action = tabs.export_action;
        let graph_assignment_started = tabs.graph_assignment_started;
        tabs.editor.project_shader_window(ui.ctx());
        if let Some(target) = console_target {
            if let Err(error) = self.open_console_target(target) {
                self.editor.error = Some(format!("Open Console link: {error:#}"));
            } else {
                self.editor.error = None;
            }
            ui.ctx().request_repaint();
        }
        if let Some(action) = export_action {
            self.dispatch_export_action(action);
        }
        if Editor::take_ui_inspector_request(ui.ctx()) || graph_assignment_started {
            if let Err(error) = self.activate_panel(Panel::Inspector) {
                self.editor.error = Some(format!("Open Inspector: {error:#}"));
            }
            ui.ctx().request_repaint();
        }
        if let Some(panel) = open_git_panel {
            if let Err(error) = self.activate_panel(panel) {
                self.editor.error = Some(format!("Open {}: {error:#}", panel.label()));
            }
            ui.ctx().request_repaint();
        }
        if let Some(panel) = detach
            && let Err(error) = self.tool_window(panel, WindowOperation::Open)
        {
            self.editor.error = Some(format!("{}: {error:#}", panel.label()));
        }
        if scene_opened && !self.layout.panel_active(Panel::Viewport) {
            if let Err(error) = self.layout.activate_panel(Panel::Viewport) {
                self.editor.error = Some(format!("Open viewport: {error:#}"));
            }
            ui.ctx().request_repaint();
        }
        let lighting_requested = Editor::take_scene_lighting_request(ui.ctx());
        let variables_requested = Editor::take_gameplay_variables_request(ui.ctx());
        let picked_entity =
            std::mem::take(&mut self.editor.viewport_tools.inspector_requested_by_pick);
        if hierarchy_panel == Some(Panel::Assets) {
            if let Err(error) = self.activate_panel(Panel::Assets) {
                self.editor.error = Some(format!("Open Assets: {error:#}"));
            }
            ui.ctx().request_repaint();
        }
        if hierarchy_panel == Some(Panel::SceneSettings)
            || lighting_requested
            || variables_requested
        {
            if let Err(error) = self.activate_panel(Panel::SceneSettings) {
                self.editor.error = Some(format!("Open Scene Settings: {error:#}"));
            } else if variables_requested {
                self.editor.focus_gameplay_variables(ui.ctx());
            }
            ui.ctx().request_repaint();
        } else if picked_entity {
            match self.layout.show_inspector_over_scene_settings() {
                Ok(true) => ui.ctx().request_repaint(),
                Ok(false) => {}
                Err(error) => self.editor.error = Some(format!("Open Inspector: {error:#}")),
            }
        }
        if self.editor.take_project_settings_request(ui.ctx()) {
            if let Err(error) = self.open_tool(Panel::ProjectSettings) {
                self.editor.error = Some(format!("Open Project Settings: {error:#}"));
            }
            ui.ctx().request_repaint();
        }
        if self.editor.script_editor.take_focus_request() {
            if let Err(error) = self.activate_panel(Panel::ScriptEditor) {
                self.editor.error = Some(format!("Open Scripts — {error:#}"));
            }
            ui.ctx().request_repaint();
        }
        if self.editor.extensions.take_panel_sync() {
            self.sync_extension_panels();
        }
        if let Some(panel) = self.editor.extensions.take_panel_focus() {
            if let Err(error) = self.activate_panel(panel) {
                self.editor.error = Some(format!("Open {}: {error:#}", panel.label()));
            }
            ui.ctx().request_repaint();
        }
        if !inspector_drawn {
            self.editor.cancel_inspector_gesture();
        }
        self.editor.reconcile_particle_preview();
        if !viewport_drawn {
            self.editor.camera_monitor.request(None);
            self.editor.cancel_viewport_gesture();
            self.editor.cancel_terrain_stroke();
            self.editor.navigation.abandon_capture();
            self.editor.release_game_input();
        }
        let visible = self.profiler_visible();
        self.editor
            .sync_profiler_visibility(visible && viewport_drawn && profiler_drawn && !minimized);
        self.editor.poll_profiler(ui.ctx());
        self.show_tool_windows(ui.ctx());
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
        if self.editor.show_recovery(ui.ctx()) {
            return;
        }
        if let Some(created) = self.editor.show_new_scene_dialog(ui.ctx()) {
            if created && let Err(error) = self.activate_panel(Panel::Viewport) {
                self.editor.error = Some(format!("Open viewport: {error:#}"));
            }
            return;
        }
        if let Some(saved) = self.editor.show_prefab_capture(ui.ctx()) {
            if saved && let Err(error) = self.activate_panel(Panel::Prefabs) {
                self.editor.error = Some(format!("Open Prefabs: {error:#}"));
            }
            return;
        }
        if self.editor.show_save_copy_dialog(ui.ctx()) || self.editor.show_camera_settings(ui.ctx())
        {
            return;
        }
        if self.editor.show_rebind_dialog(ui.ctx()) {
            return;
        }
        if self.editor.show_play_position_dialog(ui.ctx()) {
            return;
        }
        if self.editor.show_goal_setup(ui.ctx()) {
            return;
        }
        if self.editor.show_demo_conversion(ui.ctx()) {
            return;
        }
        if self.editor.show_component_migration(ui.ctx()) {
            return;
        }
        if self.show_scene_run_dialog(ui.ctx()) {
            return;
        }
        if !self.editor.play.active() && help::Help::shortcut(ui) {
            self.project_search_blocked();
            self.open_help(ui.ctx());
        }
        if self.help.is_open() {
            self.show_help(ui.ctx());
            return;
        }
        if self.show_project_search(ui.ctx()) {
            return;
        }
        if self.should_open_search(ui.ctx()) {
            self.editor.search_request = Some(SearchMode::Named);
        }
        if !play_shortcut_used {
            self.editor.handle_shortcut(ui.ctx());
        }
        self.editor.action_palette(ui);
        self.open_requested_search(ui.ctx());
        self.show_project_search(ui.ctx());
        self.dispatch_scene_run_action(ui.ctx());
    }

    fn open_help(&mut self, ctx: &egui::Context) {
        self.editor.navigation.abandon_capture();
        self.editor.release_game_input();
        self.help.open(ctx);
    }

    fn close_dialog(&mut self, ctx: &egui::Context) {
        let response = egui::Modal::new(egui::Id::new("unsaved-document")).show(ctx, |ui| {
            ui.heading("Save changes before closing?");
            if let Some(error) = &self.editor.error {
                ui.colored_label(ui.visuals().error_fg_color, error);
            }
            ui.horizontal(|ui| {
                if ui.button("Save and close").clicked() {
                    match self.save_changes() {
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
    source_control: &'a mut source_control::SourceControl,
    export_action: Option<ExportAction>,
    export_starts_allowed: bool,
    viewport_drawn: bool,
    inspector_drawn: bool,
    profiler_drawn: bool,
    scene_opened: bool,
    graph_assignment_started: bool,
    hierarchy_panel: Option<Panel>,
    console_target: Option<super::profiler::LogTarget>,
    detach: Option<Panel>,
}

impl TabViewer for EditorTabs<'_> {
    type Tab = Panel;

    fn id(&mut self, panel: &mut Panel) -> egui::Id {
        egui::Id::new(*panel)
    }

    fn title(&mut self, panel: &mut Panel) -> egui::WidgetText {
        if let Panel::Plugin(id) = *panel
            && let Some(label) = self.editor.extensions.dock_label(id)
        {
            return label.into();
        }
        panel.label().into()
    }

    fn context_menu(&mut self, ui: &mut egui::Ui, panel: &mut Panel, _path: NodePath) {
        if tool_windows::PANELS.contains(panel) && ui.button("Undock").clicked() {
            self.detach = Some(*panel);
            ui.close();
        }
    }

    fn allowed_in_windows(&self, _panel: &mut Panel) -> bool {
        false
    }

    fn on_close(&mut self, panel: &mut Panel) -> egui_dock::tab_viewer::OnCloseResponse {
        if *panel == Panel::Preferences {
            self.editor.keymap.discard_draft();
        }
        egui_dock::tab_viewer::OnCloseResponse::Close
    }

    fn scroll_bars(&self, _panel: &Panel) -> [bool; 2] {
        [false, false]
    }

    fn ui(&mut self, ui: &mut egui::Ui, panel: &mut Panel) {
        match panel {
            Panel::Viewport => self.viewport_drawn = show_viewport(ui, self.editor),
            Panel::Hierarchy => {
                let scope =
                    ui.make_persistent_id(self.editor.document.as_ref().map(Document::path));
                self.hierarchy_panel = ui.push_id(scope, |ui| self.editor.hierarchy(ui)).inner;
            }
            Panel::Project => self.scene_opened = self.editor.project_browser(ui),
            Panel::Assets => self.graph_assignment_started = self.editor.assets_panel(ui),
            Panel::Prefabs => self.editor.prefab_browser(ui),
            Panel::Input => self.editor.input_panel(ui),
            Panel::Export => {
                let root = self.editor.document.as_ref().map(Document::root);
                let available = self.export_starts_allowed
                    && root.is_some()
                    && !self.editor.session.has_active_transaction();
                self.export_action = self.exporter.show(
                    ui,
                    available,
                    root,
                    &self.editor.extensions.current().export_presets,
                    self.editor.session.project().nvidia().is_some(),
                );
            }
            Panel::Inspector | Panel::RuntimeUi => {
                self.inspector_drawn = has_drawable_area(ui);
                if self.inspector_drawn {
                    if self.editor.ui_inspector_active() {
                        self.editor.ui_authoring_inspector(ui);
                    } else {
                        self.editor.inspector_header(ui);
                        let scroll = egui::ScrollArea::vertical().show(ui, |ui| {
                            ui.add_enabled_ui(!self.editor.play.active(), |ui| {
                                self.editor.inspector(ui)
                            });
                            self.editor.runtime_components_inspector(ui);
                            self.editor.animation_event_log(ui);
                        });
                        settle_inspector_scrollbar(ui.ctx(), &scroll);
                    }
                }
            }
            Panel::Console => {
                self.console_target = self.editor.diagnostics(ui);
            }
            Panel::EditHistory => self.editor.edit_history_panel(ui),
            Panel::Profiler => {
                self.profiler_drawn = has_drawable_area(ui);
                if self.profiler_drawn {
                    self.editor.profiler_panel(ui);
                }
            }
            Panel::SceneSettings => self.editor.scene_settings_panel(ui),
            Panel::ScriptEditor => self.editor.script_editor_panel(ui),
            Panel::SourceControl | Panel::GitHistory | Panel::GitDiff => self.source_control.show(
                ui,
                self.editor.document.as_ref(),
                *panel,
                self.editor.session.is_dirty(),
            ),
            Panel::Preferences | Panel::ProjectSettings => {
                tool_windows::settings_panel(self.editor, ui, *panel)
            }
            Panel::ExtensionTools | Panel::Plugin(_) => {
                if has_drawable_area(ui) {
                    let scope =
                        ui.make_persistent_id(self.editor.document.as_ref().map(Document::path));
                    ui.push_id(scope, |ui| match *panel {
                        Panel::Plugin(id) => self.editor.extension_dock(ui, id),
                        _ => self.editor.extension_panels(ui),
                    });
                }
            }
        }
    }
}

fn main_menu(ui: &mut egui::Ui, title: &'static str, contents: impl FnOnce(&mut egui::Ui)) {
    let group = ui.make_persistent_id("main-menus");
    let id = group.with(title);
    let context = ui.ctx().clone();
    let current = context.data(|data| data.get_temp::<egui::Id>(group));
    let tracked_open = current.filter(|id| egui::Popup::is_id_open(&context, *id));
    let response = ui.add(egui::Button::selectable(tracked_open == Some(id), title).frame(false));
    let popup = egui::Popup::menu(&response)
        .id(id)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
    // Hover-switch only within this menubar while egui 0.35 is pinned.
    let popup =
        if response.hovered() && !response.clicked() && tracked_open.is_some_and(|open| open != id)
        {
            popup.open_memory(egui::SetOpenCommand::Bool(true))
        } else {
            popup
        };
    if popup.show(contents).is_some() {
        context.data_mut(|data| data.insert_temp(group, id));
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

fn settle_inspector_scrollbar<R>(
    ctx: &egui::Context,
    scroll: &egui::scroll_area::ScrollAreaOutput<R>,
) {
    let overflow = scroll.content_size.y > scroll.inner_rect.height().ceil();
    // egui 0.35 uses this ID for vertical scrollbar visibility.
    ctx.animate_bool_with_time(scroll.id.with("v"), overflow, 0.0);
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Modifiers, PointerButton, Pos2, RawInput, Rect, vec2};
    use egui_dock::{DockState, NodeIndex};

    struct TestTabs;

    #[test]
    fn menubar_keeps_direct_actions_open_and_dismisses_window_actions() {
        fn location(output: &egui::FullOutput, label: &str) -> Pos2 {
            output
                .shapes
                .iter()
                .find_map(|clipped| match &clipped.shape {
                    egui::Shape::Text(text) if text.galley.text() == label => {
                        Some(text.visual_bounding_rect().center())
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("missing menu item {label}"))
        }

        let ctx = egui::Context::default();
        let mut toggled = false;
        let mut opened_dialog = false;
        let group = std::cell::Cell::new(None);
        let mut frame = |events| {
            ctx.run_ui(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(640.0, 360.0))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    egui::MenuBar::new().ui(ui, |ui| {
                        group.set(Some(ui.make_persistent_id("main-menus")));
                        main_menu(ui, "View", |ui| {
                            ui.checkbox(&mut toggled, "Construction grid");
                            ui.menu_button("Camera", |ui| {
                                if ui.button("Camera settings…").clicked() {
                                    opened_dialog = true;
                                    ui.close();
                                }
                            });
                        });
                    });
                },
            )
        };
        let click = |frame: &mut dyn FnMut(Vec<Event>) -> egui::FullOutput, pos| {
            let button = |pressed| Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            frame(vec![Event::PointerMoved(pos), button(true)]);
            frame(vec![button(false)]);
            frame(vec![])
        };
        let open =
            |ctx: &egui::Context| egui::Popup::is_id_open(ctx, group.get().unwrap().with("View"));

        let output = frame(vec![]);
        let output = click(&mut frame, location(&output, "View"));
        let output = click(&mut frame, location(&output, "Construction grid"));
        assert!(open(&ctx));

        frame(vec![Event::PointerMoved(location(&output, "Camera"))]);
        let output = frame(vec![]);
        click(&mut frame, location(&output, "Camera settings…"));
        assert!(!open(&ctx));
        assert!(toggled);
        assert!(opened_dialog);
    }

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
    fn inspector_scrollbar_appears_and_disappears_on_the_next_pass() {
        let context = egui::Context::default();
        context.global_style_mut(|style| {
            style.animation_time = 0.2;
            style.spacing.scroll.floating = false;
        });
        let bar_width = context.global_style().spacing.scroll.allocated_width();
        let mut time = 0.0;
        let mut frame = |content_height| {
            time += 1.0 / 60.0;
            let mut width = 0.0;
            let _ = context.run_ui(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(240.0, 160.0))),
                    time: Some(time),
                    ..Default::default()
                },
                |ui| {
                    let scroll = egui::ScrollArea::vertical()
                        .auto_shrink(false)
                        .show(ui, |ui| {
                            ui.allocate_space(vec2(30.0, content_height));
                        });
                    width = scroll.inner_rect.width();
                    settle_inspector_scrollbar(ui.ctx(), &scroll);
                },
            );
            width
        };

        let unobstructed_width = frame(40.0);
        frame(480.0);
        assert_eq!(frame(480.0), unobstructed_width - bar_width);
        frame(40.0);
        assert_eq!(frame(40.0), unobstructed_width);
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
