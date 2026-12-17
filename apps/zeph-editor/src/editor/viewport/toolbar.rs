use eframe::egui::{self, RichText};
use zeph_rhi::AntiAliasing;

use super::{Editor, Preview, anti_aliasing_label};
use crate::editor::{actions, play::Mode, theme, workbench_inspector::inspector_button_width};

const WIDE_TOOLBAR_MIN_WIDTH: f32 = 640.0;
const WIDE_TOOLBAR_MIN_HEIGHT: f32 = 280.0;

pub(super) fn wrap_picker(ui: &mut egui::Ui, label: &str, next: &str) {
    // A nested combo box cannot wrap back to the start of its parent's row.
    let spacing = ui.spacing();
    let picker = inspector_button_width(ui, label) + spacing.icon_width + spacing.icon_spacing;
    let width =
        picker.max(spacing.combo_width) + spacing.item_spacing.x + inspector_button_width(ui, next);
    if ui.available_rect_before_wrap().width() < width {
        ui.end_row();
    }
}

impl Editor {
    pub(super) fn viewport_toolbar(
        &mut self,
        ui: &mut egui::Ui,
    ) -> Option<super::grid::GridReadout> {
        let compact = ui.available_width() < WIDE_TOOLBAR_MIN_WIDTH
            || ui.available_height() < WIDE_TOOLBAR_MIN_HEIGHT;
        let mut grid = None;
        let show_tools = ui
            .horizontal_wrapped(|ui| {
                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                if self.ui_canvas_toolbar(ui) {
                    return None;
                }
                if self.play.active() {
                    self.viewport_play_toolbar(ui, compact);
                    return None;
                }
                grid = self.construction_grid_toggle(ui);
                if grid.is_none() {
                    ui.heading("Viewport");
                }
                let tick = self.preview.as_ref().map_or(0, Preview::tick);
                ui.label(
                    RichText::new(format!("Tick {tick}"))
                        .monospace()
                        .color(ui.visuals().weak_text_color()),
                );
                if self.showing_recipe_preview() {
                    ui.label("Recipe preview");
                    if ui.button("Apply").clicked()
                        && let Err(error) = self.apply_recipe_preview()
                    {
                        self.error = Some(format!("Recipe: {error:#}"));
                    }
                    if ui.button("Cancel").clicked() {
                        self.clear_recipe_preview();
                    }
                    return None;
                }
                let editing = self.session.has_active_transaction();
                self.lighting_button(ui);
                if compact {
                    self.viewport_views(ui);
                    self.tool_action(ui, actions::PLAY_START, None);
                    let button = ui.button("Viewport tools");
                    if button.clicked() {
                        self.viewport_tools.compact_toolbar_open = true;
                    }
                    return Some(button);
                }
                self.viewport_scene_tools(ui, editing);
                self.viewport_views(ui);
                self.viewport_step_controls(ui, editing);
                self.viewport_quality_controls(ui, editing);
                self.tool_action(ui, actions::PLAY_START, None);
                self.viewport_lod_readout(ui);
                None
            })
            .inner;
        if let Some(button) = show_tools {
            if self.viewport_tools.compact_toolbar_open
                && self.show_compact_viewport_tools(ui.ctx())
            {
                self.viewport_tools.compact_toolbar_open = false;
                button.request_focus();
            }
        } else {
            self.viewport_tools.compact_toolbar_open = false;
        }
        self.lighting_window(ui.ctx());
        grid
    }

    fn viewport_play_toolbar(&mut self, ui: &mut egui::Ui, compact: bool) {
        let Some(session) = &self.play.session else {
            return;
        };
        let tick = session.tick;
        if !compact {
            ui.heading(&self.session.project().scenes[session.scene].title);
            play_readout(
                ui,
                egui::TextStyle::Monospace,
                "Tick 99999999",
                &format!("Tick {tick}"),
                theme::play(ui),
            );
        }
        let paused = self.play.mode() == Mode::Paused;
        self.tool_action(
            ui,
            actions::PLAY_PAUSE,
            Some(if paused { "Resume" } else { "Pause" }),
        );
        self.tool_action(ui, actions::PLAY_STEP, Some("Step"));
        self.tool_action(ui, actions::PLAY_STOP, Some("Stop"));
        self.play_script_errors(ui);
        if compact {
            ui.end_row();
        } else {
            self.play_audio_toolbar(ui);
        }
        self.viewport_display_control(ui);
        if compact {
            play_readout(
                ui,
                egui::TextStyle::Small,
                "Tick 999999",
                &format!("Tick {tick}"),
                theme::play(ui),
            );
            self.play_audio_toolbar(ui);
        }
        if !paused
            && self
                .play
                .session
                .as_ref()
                .is_some_and(|play| play.input.is_some())
        {
            let hint = "Click the game view to control it.";
            let (style, prompt) = if compact {
                (egui::TextStyle::Small, "Click game view")
            } else {
                (egui::TextStyle::Body, hint)
            };
            if self.game_input_captured(ui.ctx()) {
                play_readout(ui, style, prompt, "Game input on", theme::accent(ui));
            } else {
                play_readout(ui, style, prompt, prompt, ui.visuals().weak_text_color())
                    .on_hover_text(hint);
            }
        }
        if paused {
            self.tool_action(ui, actions::APPLY_PLAY_POSITIONS, Some("Apply Positions"));
        }
    }

    fn show_compact_viewport_tools(&mut self, ctx: &egui::Context) -> bool {
        let editing = self.session.has_active_transaction();
        let modal = egui::Modal::new(egui::Id::new("viewport-tools")).show(ctx, |ui| {
            ui.set_min_width(220.0);
            ui.heading("Viewport tools");
            egui::ScrollArea::vertical()
                .max_height((ctx.content_rect().height() - 96.0).max(64.0))
                .show(ui, |ui| {
                    self.viewport_scene_tools(ui, editing);
                    ui.horizontal_wrapped(|ui| self.viewport_step_controls(ui, editing));
                    self.viewport_quality_controls(ui, editing);
                    self.viewport_lod_readout(ui);
                });
            ui.button("Close").clicked()
        });
        modal.inner || modal.should_close()
    }

    fn viewport_scene_tools(&mut self, ui: &mut egui::Ui, editing: bool) {
        ui.add_enabled_ui(!editing, |ui| self.viewport_camera_controls(ui));
        self.camera_monitor_toggle(ui);
        ui.add_enabled_ui(self.transform_tools_enabled(), |ui| {
            self.transform_controls(ui);
        });
    }

    fn viewport_step_controls(&mut self, ui: &mut egui::Ui, editing: bool) {
        if ui
            .add_enabled(self.preview_ready && !editing, egui::Button::new("Step"))
            .clicked()
            && let Err(error) = self.step_preview()
        {
            self.error = Some(format!("{error:#}"));
        }
        let reset_label = if self.preview_ready { "Reset" } else { "Retry" };
        if ui
            .add_enabled(!editing, egui::Button::new(reset_label))
            .clicked()
            && let Err(error) = self.reset_preview()
        {
            self.error = Some(format!("{error:#}"));
        }
    }

    fn viewport_quality_controls(&mut self, ui: &mut egui::Ui, editing: bool) {
        let mut selected_aa = self.anti_aliasing;
        let mut temporal = self.temporal_aa;
        let label = if self.lightweight_preview_active() {
            "AA Off (reduced preview)"
        } else if temporal && self.viewport_ascii_source().is_some() {
            "TAA (paused)"
        } else if temporal {
            "TAA"
        } else {
            anti_aliasing_label(selected_aa)
        };
        wrap_picker(ui, label, "Preview");
        ui.add_enabled_ui(!editing, |ui| {
            egui::ComboBox::from_id_salt("viewport-anti-aliasing")
                .selected_text(label)
                .show_ui(ui, |ui| {
                    for mode in AntiAliasing::SPATIAL {
                        if ui
                            .selectable_label(
                                !temporal && selected_aa == mode,
                                anti_aliasing_label(mode),
                            )
                            .clicked()
                        {
                            selected_aa = mode;
                            temporal = false;
                            ui.close();
                        }
                    }
                    if ui.selectable_label(temporal, "Temporal AA").clicked() {
                        temporal = true;
                        ui.close();
                    }
                });
        });
        if self.anti_aliasing != selected_aa
            && let Err(error) = self.set_workspace_aa(selected_aa)
        {
            self.error = Some(format!("{error:#}"));
        } else {
            self.set_temporal_aa(temporal);
        }
        ui.add_enabled_ui(!editing, |ui| self.viewport_preview_options(ui));
    }

    fn viewport_lod_readout(&self, ui: &mut egui::Ui) {
        if let Some(lod) = self
            .mesh_lod_reports()
            .find(|lod| lod.entity == self.entities.selected())
        {
            ui.label(format!("LOD {}, {} triangles", lod.level, lod.triangles))
                .on_hover_text(format!("Full detail uses {} triangles", lod.base_triangles));
        }
    }

    fn viewport_preview_options(&mut self, ui: &mut egui::Ui) {
        let preferences = self.extensions.current();
        let mut lightweight = preferences.lightweight_preview;
        let mut fast_drag = preferences.fast_indexed_drag();
        let mut placement = !preferences.hide_asset_drop_preview;
        ui.menu_button("Preview", |ui| {
            ui.label("Viewport quality");
            let scene = ui.radio_value(&mut lightweight, false, "Scene quality");
            let reduced = ui.radio_value(&mut lightweight, true, "Reduced resolution")
                .on_hover_text("Use a smaller render target and skip anti-aliasing while editing");
            ui.separator();
            let drag = ui.checkbox(&mut fast_drag, "Guide-only dragging")
                .on_hover_text("Update the guide and Inspector during Move, Rotate, and Scale. Apply the scene view on release.");
            let marker = ui.checkbox(&mut placement, "Asset placement preview");
            if (scene.changed() || reduced.changed() || drag.changed() || marker.changed())
                && let Err(error) = self.set_workspace_preview_options(lightweight, fast_drag, placement)
            {
                self.error = Some(format!("Viewport preferences: {error:#}"));
            }
        });
    }
}

fn play_readout(
    ui: &mut egui::Ui,
    style: egui::TextStyle,
    reserve: &str,
    text: &str,
    color: egui::Color32,
) -> egui::Response {
    // Wrapping between pointer press and release would move the game under the pointer.
    let font = style.resolve(ui.style());
    let size = ui
        .painter()
        .layout_no_wrap(reserve.to_owned(), font.clone(), color)
        .size();
    ui.add_sized(
        size,
        egui::Label::new(RichText::new(text).font(font).color(color)).truncate(),
    )
}
