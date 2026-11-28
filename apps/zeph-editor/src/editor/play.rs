use std::{
    collections::HashSet,
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use eframe::egui;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use zeph_render::action_replay::{Recorder, Recording, RuntimeInput as RecordedInput};
use zeph_render::{Project, SceneRenderer};
use zeph_rhi::Extent;
use zeph_schedule::FIXED_HZ;

use super::Editor;
use crate::preview::{PreviewSettings, SIZE, tick_time};

mod audio;
mod positions;
mod recording;
mod ui_actions;

const CLOCK_SCALE: u128 = 1_000_000_000;
const MAX_CATCH_UP: u32 = 4;
const MAX_CONTROL_STEPS: u32 = 240;
static NEXT_PLAY_SESSION: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Mode {
    Editing,
    Playing,
    Paused,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Command {
    Start,
    StartRecording,
    StartUiTest,
    Pause,
    Resume,
    Step,
    Advance { ticks: u32 },
    Stop,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum ViewCommand {
    Orbit { yaw: f32, pitch: f32 },
    Zoom { distance_delta: f32 },
    ToggleProjection,
}

#[derive(Default)]
pub(super) struct Play {
    pub session: Option<Session>,
    pub(super) audio: audio::Controller,
    last_recording: Option<Recording>,
    recording_path: String,
}

pub(super) struct Session {
    pub scene: usize,
    pub renderer: SceneRenderer,
    pub tick: u32,
    paused: bool,
    clock: Option<Instant>,
    remainder: u128,
    ui_test: Option<PreviewSettings>,
    focus_test_view: bool,
    instance: u64,
    position_dialog: Option<positions::PositionDialog>,
    pub(super) input: Option<super::input::RuntimeInput>,
    recording: Option<recording::Capture>,
    reported_script_faults: HashSet<String>,
}

impl Play {
    pub fn mode(&self) -> Mode {
        match &self.session {
            None => Mode::Editing,
            Some(session) if session.paused => Mode::Paused,
            Some(_) => Mode::Playing,
        }
    }

    pub fn active(&self) -> bool {
        self.session.is_some()
    }

    pub fn state(&self) -> Value {
        json!({
            "mode": self.mode(),
            "tick": self.session.as_ref().map(|session| session.tick),
            "fixed_hz": FIXED_HZ,
            "ui_test": self.session.as_ref().is_some_and(|session| session.ui_test.is_some()),
            "recording": self.session.as_ref().is_some_and(|session| session.recording.is_some()),
            "recording_error": self.session.as_ref().and_then(|session| session.recording.as_ref()?.error.as_ref()),
            "last_recording": self.last_recording.as_ref().map(recording::summary),
        })
    }
}

impl Session {
    fn new(project: &Project, scene: usize, ui_test: Option<PreviewSettings>) -> Result<Self> {
        let mut renderer = SceneRenderer::new(project, scene)?;
        if let Some(menu) = renderer.menu_mut() {
            if let Some(settings) = ui_test {
                menu.set_test_insets(settings.insets);
            }
            menu.layout(
                ui_test.map_or([SIZE.width as f32, SIZE.height as f32], |settings| {
                    settings.dimensions()
                }),
                [0.0; 4],
            )?;
        }
        Ok(Self {
            scene,
            renderer,
            tick: 0,
            paused: false,
            clock: None,
            remainder: 0,
            ui_test,
            focus_test_view: false,
            instance: NEXT_PLAY_SESSION.fetch_add(1, Ordering::Relaxed),
            position_dialog: None,
            recording: None,
            reported_script_faults: HashSet::new(),
            input: project.scenes[scene]
                .supports_replay()
                .then(|| {
                    super::input::RuntimeInput::new(
                        project.input_map(),
                        project.scenes[scene].duel().is_some(),
                    )
                })
                .transpose()?,
        })
    }

    pub fn extent(&self) -> Extent {
        self.ui_test.map_or(SIZE, |settings| settings.extent())
    }

    pub(super) fn testing_ui(&self) -> bool {
        self.ui_test.is_some()
    }

    fn dimensions(&self) -> [f32; 2] {
        let extent = self.extent();
        [extent.width as f32, extent.height as f32]
    }

    fn advance(&mut self, project: &Project, steps: u32) -> Result<()> {
        self.collect_menu_input();
        let final_tick = self
            .tick
            .checked_add(steps)
            .context("Play tick limit reached")?;
        while self.tick < final_tick {
            let tick = self.tick + 1;
            let frame = self
                .input
                .as_mut()
                .map(|input| input.advance(&mut self.renderer))
                .transpose()?;
            self.renderer
                .frame_at_current_pose(project, Extent::default(), tick_time(tick))?;
            self.tick = tick;
            if let Some(frame) = frame {
                self.record_step(frame);
            }
        }
        Ok(())
    }

    fn update_menu(&mut self) -> Result<(bool, bool)> {
        let (owned, changed) = match self.input.as_mut().zip(self.renderer.menu_mut()) {
            Some((input, menu)) => input.update_menu(menu),
            None => Ok((false, false)),
        }?;
        let gameplay_changed = self.renderer.dispatch_gameplay_ui_actions()?;
        self.collect_menu_input();
        Ok((owned, changed || gameplay_changed))
    }

    fn change_view(&mut self, command: ViewCommand) -> Result<()> {
        let input = match command {
            ViewCommand::Orbit { yaw, pitch } => {
                ensure!(
                    yaw.is_finite() && pitch.is_finite(),
                    "Game view rotation must be finite"
                );
                self.renderer.orbit(yaw, pitch);
                RecordedInput::Orbit { yaw, pitch }
            }
            ViewCommand::Zoom { distance_delta } => {
                ensure!(distance_delta.is_finite(), "Game view zoom must be finite");
                self.renderer.zoom(distance_delta);
                RecordedInput::Zoom { distance_delta }
            }
            ViewCommand::ToggleProjection => {
                self.renderer.toggle_projection();
                RecordedInput::ToggleProjection
            }
        };
        self.record_event(input);
        Ok(())
    }

    fn navigation_pointer(
        &mut self,
        position: [f64; 2],
        intent: zeph_render::NavigationPointer,
    ) -> Result<()> {
        let point = self
            .renderer
            .navigation_pointer_hit(self.extent(), position, intent)?;
        self.record_event(RecordedInput::NavigationPoint { point, intent });
        Ok(())
    }

    fn due(&mut self, now: Instant) -> (u32, Duration) {
        if let Some(last) = self.clock.replace(now) {
            self.remainder += now.saturating_duration_since(last).as_nanos() * u128::from(FIXED_HZ);
        }
        let steps = (self.remainder / CLOCK_SCALE).min(u128::from(MAX_CATCH_UP)) as u32;
        self.remainder %= CLOCK_SCALE;
        let until_tick = (CLOCK_SCALE - self.remainder).div_ceil(u128::from(FIXED_HZ));
        (steps, Duration::from_nanos(until_tick as u64))
    }
}

impl Editor {
    pub(super) fn ensure_editing(&self) -> Result<()> {
        ensure!(
            !self.play.active(),
            "Stop play before changing the edit session"
        );
        Ok(())
    }

    pub(super) fn change_play(&mut self, command: Command) -> Result<()> {
        if matches!(
            command,
            Command::Start | Command::StartUiTest | Command::StartRecording
        ) {
            ensure!(!self.play.active(), "A play session is already running");
            ensure!(
                !self.session.has_active_transaction(),
                "Finish or cancel the current edit first"
            );
            let project = self.session.project();
            let scene = project.scene_index(Some(&self.selected))?;
            let ui_test = if matches!(command, Command::StartUiTest) {
                Some(
                    self.runtime_ui_preview()
                        .context("Enable runtime UI authoring preview first")?,
                )
            } else {
                None
            };
            let mut session = Session::new(project, scene, ui_test)?;
            session.focus_test_view = ui_test.is_some();
            if matches!(command, Command::StartRecording) {
                ensure!(
                    session.input.is_some(),
                    "This scene does not support replay"
                );
                session.recording = Some(recording::Capture::new(Recorder::live(
                    project,
                    &session.renderer,
                    scene,
                )?));
                if let Some(menu) = session.renderer.menu_mut() {
                    menu.record_input();
                }
                if self.play.recording_path.is_empty() {
                    self.play.recording_path = "actions.json".into();
                }
            } else {
                session.allow_scene_actions()?;
            }
            self.clear_recipe_preview();
            self.navigation.abandon_capture();
            self.terrain_tools.enabled = false;
            self.particle_preview = None;
            self.install_play_session(session);
            self.status = if matches!(command, Command::StartRecording) {
                format!("Recording Play in {}", self.selected)
            } else if ui_test.is_some() {
                "Testing runtime UI at preview size".into()
            } else {
                format!("Playing {}", self.selected)
            };
            return Ok(());
        }
        if matches!(command, Command::Stop) {
            self.release_game_input();
            let session = self
                .play
                .session
                .take()
                .context("There is no play session")?;
            self.return_to_editing();
            self.finish_recording(session);
            return Ok(());
        }
        let session = self
            .play
            .session
            .as_mut()
            .context("There is no play session")?;
        match command {
            Command::Pause => {
                ensure!(!session.paused, "Play is already paused");
                session.paused = true;
                session.clock = None;
                session.remainder = 0;
                self.status = "Play paused".into();
            }
            Command::Resume => {
                ensure!(session.paused, "Play is already running");
                session.paused = false;
                session.position_dialog = None;
                self.status = "Play resumed".into();
            }
            Command::Step | Command::Advance { .. } => {
                ensure!(session.paused, "Pause play before stepping");
                let steps = match command {
                    Command::Advance { ticks } => ticks,
                    _ => 1,
                };
                ensure!(
                    (1..=MAX_CONTROL_STEPS).contains(&steps),
                    "Advance from 1 to 240 ticks per request"
                );
                let (menu_owns_tick, _) = session.update_menu()?;
                if self.handle_play_scene_action()? {
                    return Ok(());
                }
                let session = self.play.session.as_mut().expect("active play session");
                if !menu_owns_tick
                    && let Err(error) = session.advance(self.session.project(), steps)
                {
                    self.fail_play();
                    return Err(error).context("Advance play");
                }
                self.preview_pending = true;
            }
            Command::Start | Command::StartUiTest | Command::StartRecording | Command::Stop => {
                unreachable!()
            }
        }
        self.note_play_script_faults();
        self.sync_play_audio();
        Ok(())
    }

    pub(super) fn drive_play(&mut self, ctx: &egui::Context) -> Result<()> {
        let Some(session) = self.play.session.as_mut() else {
            return Ok(());
        };
        let (menu_owns_tick, changed) = match session.update_menu() {
            Ok(outcome) => outcome,
            Err(error) => {
                self.error = Some(format!("Runtime UI: {error:#}"));
                (true, false)
            }
        };
        if changed {
            self.preview_pending = true;
        }
        match self.handle_play_scene_action() {
            Ok(true) => {
                ctx.request_repaint();
                return Ok(());
            }
            Ok(false) => (),
            Err(error) => self.error = Some(format!("Runtime UI: {error:#}")),
        }
        let session = self.play.session.as_mut().expect("active play session");
        if menu_owns_tick || session.paused {
            session.clock = None;
            session.remainder = 0;
            if session.renderer.menu().is_some() {
                ctx.request_repaint_after(Duration::from_millis(16));
            } else if self.play.audio.pending() {
                ctx.request_repaint_after(Duration::from_millis(32));
            }
            self.sync_play_audio();
            return Ok(());
        }
        let (steps, delay) = session.due(Instant::now());
        if steps > 0 {
            session.advance(self.session.project(), steps)?;
            self.preview_pending = true;
        }
        self.note_play_script_faults();
        self.sync_play_audio();
        ctx.request_repaint_after(delay);
        Ok(())
    }

    fn note_play_script_faults(&mut self) {
        let Some(play) = self.play.session.as_mut() else {
            return;
        };
        let scene = &self.session.project().scenes[play.scene];
        let faults = play
            .renderer
            .entity_script_faults()
            .map(|(entity, fault)| {
                (
                    "Luau",
                    zeph_render::components::LUAU_SCRIPT_ID,
                    entity,
                    fault,
                )
            })
            .chain(play.renderer.entity_wasm_faults().map(|(entity, fault)| {
                (
                    "Rust",
                    zeph_render::components::WASM_SCRIPT_ID,
                    entity,
                    fault,
                )
            }));
        for (language, component, entity, fault) in faults {
            if play.reported_script_faults.contains(entity) {
                continue;
            }
            play.reported_script_faults.insert(entity.to_owned());
            let script = scene
                .entities()
                .and_then(|scene| {
                    scene
                        .entities
                        .iter()
                        .find(|candidate| candidate.id == entity)
                })
                .and_then(|entity| entity.components.get(component))
                .and_then(|record| record.fields().get("source"))
                .and_then(serde_json::Value::as_str)
                .and_then(|id| zeph_asset::AssetId::parse(id).ok());
            use super::profiler::{LogLocation, LogTarget};
            let location = LogTarget::Entity(LogLocation {
                scene: scene.id.clone(),
                entity: entity.to_owned(),
            });
            let source = script
                .as_ref()
                .map_or_else(String::new, |id| format!(" ({id})"));
            self.profiler.note_linked_error(
                &format!("{language} Script on {entity:?}{source}: {fault}"),
                std::iter::once(location).chain(script.map(LogTarget::Script)),
            );
        }
    }

    pub(super) fn inspect_runtime_ui(&mut self) -> Result<Value> {
        let dimensions = self
            .play
            .session
            .as_ref()
            .map_or([SIZE.width as f32, SIZE.height as f32], Session::dimensions);
        if let Some(menu) = self
            .play
            .session
            .as_mut()
            .and_then(|session| session.renderer.menu_mut())
        {
            menu.layout(dimensions, [0.0; 4])?;
            let ui = menu.ui();
            let items = ui
                .items()
                .iter()
                .map(|item| {
                    let mut value = json!({
                        "id": item.id, "layer": item.layer, "rect": [item.rect.min, item.rect.max],
                        "clip": [item.clip.min, item.clip.max], "enabled": item.enabled,
                    });
                    if ui.document().nodes[item.node_index].layout.scroll_y
                        && let Some(scroll) = ui.scroll_panel(item.id)
                    {
                        value["scroll"] = json!({
                            "offset": scroll.offset, "maximum": scroll.maximum,
                            "viewport": [scroll.viewport.min, scroll.viewport.max],
                        });
                    }
                    if let zeph_ui::Widget::Toggle { setting } =
                        ui.document().nodes[item.node_index].kind
                    {
                        value["checked"] = json!(ui.toggle_value(setting));
                    }
                    if let Some(text) = ui.text_view(item.id) {
                        value["text_entry"] = json!(text);
                    }
                    if matches!(ui.document().nodes[item.node_index].kind, zeph_ui::Widget::ChoiceList { .. })
                        && let Some(rows) = ui.choice_rows(item.id)
                    {
                        let visible = rows.visible.iter().enumerate().map(|(slot, choice)| {
                            let rect = rows.row_bounds(slot);
                            json!({"index": rows.first + slot, "choice": choice, "rect": [rect.min, rect.max]})
                        }).collect::<Vec<_>>();
                        value["choices"] = json!({"total": rows.total, "active": rows.active,
                            "selected": rows.selected, "visible": visible});
                    }
                    if let Some(rows) = ui.item_rows(item.id) {
                        let visible = rows.visible.iter().enumerate().filter_map(|(slot, entry)| {
                            let rect = rows.content_row_bounds(slot, ui.scale()).intersect(rows.bounds);
                            (!rect.is_empty()).then(|| json!({"id": entry.id, "label": entry.label, "rect": [rect.min, rect.max]}))
                        }).collect::<Vec<_>>();
                        value["item_list"] = json!({"total": rows.total, "first": rows.first,
                            "active": ui.data_item(item.id, rows.active).map(|entry| &entry.id),
                            "selected": rows.selected.and_then(|index| ui.data_item(item.id, index)).map(|entry| &entry.id),
                            "visible": visible,
                            "scrollbar": rows.scrollbar(ui.scale()).map(|bar| json!({
                                "track": [bar.track.min, bar.track.max],
                                "thumb": [bar.thumb.min, bar.thumb.max],
                                "clip": [bar.clip.min, bar.clip.max],
                            }))});
                    }
                    value
                })
                .collect::<Vec<_>>();
            return Ok(
                json!({"state": menu.snapshot(), "document": ui.document(), "items": items}),
            );
        }
        let project = self.session.project();
        let index = project.scene_index(Some(&self.selected))?;
        let document = project.scenes[index]
            .runtime_ui_id()
            .and_then(|id| project.runtime_ui(id));
        Ok(json!({"state": null, "document": document, "items": []}))
    }

    pub(super) fn change_game_view(&mut self, command: ViewCommand) -> Result<()> {
        let session = self
            .play
            .session
            .as_mut()
            .context("Start play to control the game view")?;
        session.change_view(command)?;
        if matches!(command, ViewCommand::ToggleProjection) {
            self.invalidate_motion_history();
        }
        self.preview_pending = true;
        Ok(())
    }

    pub(super) fn inspect_play_components(&self, entity: &str) -> Result<Value> {
        let session = self
            .play
            .session
            .as_ref()
            .context("There is no play session")?;
        let components = session
            .renderer
            .runtime_components(entity)
            .context("Unknown play entity")?;
        Ok(json!({ "entity": entity, "tick": session.tick, "components": components }))
    }

    pub(super) fn runtime_components_inspector(&self, ui: &mut egui::Ui) {
        let Some((session, entity)) = self.play.session.as_ref().zip(self.entities.selected())
        else {
            return;
        };
        if self.session.project().scenes[session.scene].id != self.selected {
            return;
        }
        let Some(components) = session.renderer.runtime_components(entity) else {
            return;
        };
        if components.is_empty() {
            return;
        }
        ui.collapsing("Runtime components", |ui| {
            for component in components {
                let label = zeph_render::components::descriptor(component.id)
                    .map_or(component.id, |schema| schema.label);
                ui.strong(label);
                for (id, value) in component.fields {
                    ui.label(format!("{id}  {value}"));
                }
            }
        });
    }

    pub(super) fn inspect_play_frame(&mut self) -> Result<Value> {
        let session = self
            .play
            .session
            .as_mut()
            .context("There is no play session")?;
        let extent = session.extent();
        let frame = session.renderer.frame_at_current_pose(
            self.session.project(),
            extent,
            tick_time(session.tick),
        );
        let frame = match frame {
            Ok(frame) => frame,
            Err(error) => {
                self.fail_play();
                return Err(error).context("Inspect play frame");
            }
        };
        let mut hash = blake3::Hasher::new();
        for value in frame.clear {
            hash.update(&value.to_le_bytes());
        }
        for position in frame.projected_positions() {
            for value in position {
                hash.update(&value.to_le_bytes());
            }
        }
        let indexed_poses = frame.visibility_instances().map(|instances| {
            let mut hash = blake3::Hasher::new();
            for instance in instances {
                for value in instance.center_half_size {
                    hash.update(&value.to_le_bytes());
                }
            }
            hash.finalize().to_hex().to_string()
        });
        let mut report = json!({
            "scene": self.session.project().scenes[session.scene].id,
            "tick": session.tick,
            "vertices": frame.vertex_count(),
            "particles": frame.particle_count(),
            "projected_geometry_hash": hash.finalize().to_hex().to_string(),
            "indexed_instance_pose_hash": indexed_poses,
            "input_position": session.renderer.input_position(),
            "character": session.renderer.character_snapshot(),
            "navigation": session.renderer.navigation_snapshot(),
            "duel": session.renderer.duel_report()?,
        });
        if let Some(events) = session.renderer.entity_animation_events() {
            report["entity_animation_events"] = serde_json::to_value(events)?;
        }
        if let Some(values) = session.renderer.gameplay_integer_snapshot() {
            report["gameplay_integers"] = serde_json::to_value(values)?;
        }
        if let Some(values) = session.renderer.gameplay_values() {
            report["gameplay_values"] = serde_json::to_value(&*values)?;
        }
        Ok(report)
    }

    pub(super) fn restore_duel(&mut self, snapshot: zeph_render::DuelSnapshot) -> Result<()> {
        let session = self
            .play
            .session
            .as_mut()
            .context("Start Play to restore a duel")?;
        ensure!(
            session.paused,
            "Pause Play before restoring a duel snapshot"
        );
        let recorded = session
            .recording
            .as_ref()
            .map(|_| Box::new(snapshot.clone()));
        session.renderer.restore_duel(snapshot)?;
        if let Some(snapshot) = recorded {
            session.record_event(RecordedInput::RestoreDuel { snapshot });
        }
        if let Some(input) = &mut session.input {
            input.reset_after_restore();
        }
        self.preview_pending = true;
        Ok(())
    }

    pub(super) fn game_view_input(
        &mut self,
        ui: &egui::Ui,
        response: &egui::Response,
    ) -> Result<()> {
        if let Some(session) = self.play.session.as_mut() {
            if session.position_dialog.is_some() {
                ui.ctx()
                    .memory_mut(|memory| memory.surrender_focus(response.id));
                return Ok(());
            }
            let dimensions = session.dimensions();
            if let Some(input) = &mut session.input {
                let menu_had_input = session
                    .renderer
                    .menu()
                    .is_some_and(zeph_ui::menu::Menu::captures_gameplay);
                let navigation = session.renderer.has_navigation();
                if std::mem::take(&mut session.focus_test_view)
                    || (navigation
                        && !menu_had_input
                        && response.clicked_by(egui::PointerButton::Secondary))
                {
                    response.request_focus();
                }
                let scroll_used = match input.sample(response, &mut session.renderer, dimensions) {
                    Ok((changed, scroll_used)) => {
                        self.preview_pending |= changed;
                        scroll_used
                    }
                    Err(error) => {
                        self.error = Some(format!("Game view: {error:#}"));
                        false
                    }
                };
                session.collect_menu_input();
                if navigation
                    && response.hovered()
                    && !menu_had_input
                    && !session
                        .renderer
                        .menu()
                        .is_some_and(zeph_ui::menu::Menu::captures_gameplay)
                    && let Some(point) = response.interact_pointer_pos()
                {
                    use zeph_render::NavigationPointer;
                    let modifiers = ui.input(|input| input.modifiers);
                    let intent = if response.clicked_by(egui::PointerButton::Primary) {
                        Some(NavigationPointer::Select {
                            additive: modifiers.shift,
                        })
                    } else if response.clicked_by(egui::PointerButton::Secondary) {
                        if modifiers.ctrl && session.renderer.has_baked_navigation() {
                            Some(NavigationPointer::ToggleBlocker)
                        } else {
                            Some(NavigationPointer::Move {
                                queued: modifiers.shift,
                            })
                        }
                    } else {
                        None
                    };
                    if let Some(intent) = intent {
                        let relative = (point - response.rect.min) / response.rect.size();
                        let position = [
                            f64::from(relative.x * dimensions[0]),
                            f64::from(relative.y * dimensions[1]),
                        ];
                        session.navigation_pointer(position, intent)?;
                        self.preview_pending = true;
                    }
                    return Ok(());
                }
                if session.renderer.has_character()
                    && response.hovered()
                    && !session
                        .renderer
                        .menu()
                        .is_some_and(zeph_ui::menu::Menu::captures_gameplay)
                {
                    if response.dragged_by(egui::PointerButton::Secondary) {
                        let delta = response.drag_delta();
                        session.change_view(ViewCommand::Orbit {
                            yaw: -delta.x * 0.012,
                            pitch: -delta.y * 0.012,
                        })?;
                    }
                    let scroll = ui.input(|input| input.smooth_scroll_delta.y);
                    if scroll != 0.0 && !scroll_used {
                        session.change_view(ViewCommand::Zoom {
                            distance_delta: -scroll * 0.006,
                        })?;
                    }
                }
                return Ok(());
            }
        }
        if response.clicked() {
            response.request_focus();
        }
        if !response.has_focus() || ui.ctx().text_edit_focused() || ui.ctx().any_popup_open() {
            return Ok(());
        }
        let (rotation, zoom, projection) = ui.input(|input| {
            if !input.focused {
                return ([0.0, 0.0], 0.0, false);
            }
            let axis = |positive, negative| {
                i8::from(input.key_pressed(positive)) as f32
                    - i8::from(input.key_pressed(negative)) as f32
            };
            let rotation = [
                axis(egui::Key::ArrowRight, egui::Key::ArrowLeft) * 0.10,
                axis(egui::Key::ArrowUp, egui::Key::ArrowDown) * 0.10,
            ];
            let zoom = if response.hovered() {
                -input.smooth_scroll_delta.y * 0.006
            } else {
                0.0
            };
            (rotation, zoom, input.key_pressed(egui::Key::P))
        });
        if rotation != [0.0, 0.0] {
            self.change_game_view(ViewCommand::Orbit {
                yaw: rotation[0],
                pitch: rotation[1],
            })?;
        }
        if zoom != 0.0 {
            self.change_game_view(ViewCommand::Zoom {
                distance_delta: zoom,
            })?;
        }
        if projection {
            self.change_game_view(ViewCommand::ToggleProjection)?;
        }
        Ok(())
    }

    pub(super) fn navigation_order(
        &mut self,
        command: zeph_render::NavigationCommand,
    ) -> Result<()> {
        let session = self
            .play
            .session
            .as_mut()
            .context("Start Play to issue navigation orders")?;
        let recorded = session.recording.as_ref().map(|_| command.clone());
        session.renderer.navigation_command(command)?;
        if let Some(command) = recorded {
            session.record_event(RecordedInput::Navigation { command });
        }
        self.preview_pending = true;
        Ok(())
    }

    pub(super) fn navigation_pointer(
        &mut self,
        position: [f64; 2],
        intent: zeph_render::NavigationPointer,
    ) -> Result<()> {
        let session = self
            .play
            .session
            .as_mut()
            .context("Start Play to use navigation input")?;
        let extent = session.extent();
        session.renderer.frame_at_current_pose(
            self.session.project(),
            extent,
            tick_time(session.tick),
        )?;
        session.navigation_pointer(position, intent)?;
        self.preview_pending = true;
        Ok(())
    }

    pub(super) fn fail_play(&mut self) {
        self.play.session = None;
        self.return_to_editing();
    }

    fn install_play_session(&mut self, mut session: Session) {
        self.release_game_input();
        self.play.audio.clear();
        session.renderer.set_collider_debug(self.collider_view);
        let project = self.session.project();
        if self.render_state.is_some()
            && session.ui_test.is_none()
            && let Some(audio) = project.scenes[session.scene].audio()
        {
            self.play.audio.begin(project, audio, session.instance);
        }
        self.play.session = Some(session);
        self.invalidate_motion_history();
        self.preview_pending = true;
        self.preview_ready = false;
        self.error = None;
        self.sync_play_audio();
    }

    fn return_to_editing(&mut self) {
        self.play.audio.clear();
        self.invalidate_motion_history();
        self.preview_pending = true;
        self.preview_ready = false;
        self.status = "Returned to editing".into();
        self.error = None;
    }
}
