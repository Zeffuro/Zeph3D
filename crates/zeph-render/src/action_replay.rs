use std::time::Duration;

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use zeph_input::InputFrame;
use zeph_scene::FIXED_HZ;
use zeph_ui::menu::{RecordedInput, Settings};

use crate::{NavigationCommand, NavigationPointer, Project, SceneRenderer};

const TRACE_VERSION: u32 = 1;
const LIVE_VERSION: u32 = 2;
const MAX_EVENTS: usize = 16_384;
pub const MAX_TICKS: u32 = 36_000;
pub const MAX_BYTES: u64 = 8 * 1024 * 1024;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Recording {
    action_schema_version: u32,
    fixed_hz: u32,
    scene: String,
    scenario_blake3: String,
    bindings_blake3: String,
    pub ticks: u32,
    pub seed: Option<u64>,
    frames: Vec<TimedFrame>,
    navigation: Vec<TimedOrder>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    events: Vec<TimedRuntimeInput>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    initial_ui: Option<Settings>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct TimedFrame {
    tick: u32,
    input: InputFrame,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct TimedOrder {
    tick: u32,
    command: NavigationCommand,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct TimedRuntimeInput {
    tick: u32,
    input: RuntimeInput,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
#[expect(
    clippy::large_enum_variant,
    reason = "Keep the public replay event payload inline"
)]
pub enum RuntimeInput {
    Menu {
        input: RecordedInput,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        viewport: Option<MenuViewport>,
    },
    Navigation {
        command: NavigationCommand,
    },
    RestoreDuel {
        snapshot: Box<crate::DuelSnapshot>,
    },
    NavigationPoint {
        point: [f32; 2],
        intent: NavigationPointer,
    },
    Orbit {
        yaw: f32,
        pitch: f32,
    },
    Zoom {
        distance_delta: f32,
    },
    ToggleProjection,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct MenuViewport {
    pub size: [u32; 2],
    pub pixel_scale: f32,
}

pub struct Recorder {
    data: Recording,
    carried: InputFrame,
}

impl Recorder {
    pub fn new(
        project: &Project,
        scene: &SceneRenderer,
        index: usize,
        ticks: u32,
        seed: Option<u64>,
    ) -> Result<Self> {
        Ok(Self {
            data: Recording {
                action_schema_version: TRACE_VERSION,
                fixed_hz: FIXED_HZ,
                scene: project.scenes[index].id.clone(),
                scenario_blake3: scenario_hash(project, scene, index)?,
                bindings_blake3: fingerprint(project.input_map())?,
                ticks,
                seed,
                frames: Vec::new(),
                navigation: Vec::new(),
                events: Vec::new(),
                initial_ui: None,
            },
            carried: InputFrame::default(),
        })
    }

    pub fn push_frame(&mut self, tick: u32, input: InputFrame) {
        if input != self.carried {
            self.carried = input.clone().without_edges();
            self.data.frames.push(TimedFrame { tick, input });
        }
    }

    pub fn push_order(&mut self, tick: u32, command: NavigationCommand) {
        self.data.navigation.push(TimedOrder { tick, command });
    }

    pub fn live(project: &Project, scene: &SceneRenderer, index: usize) -> Result<Self> {
        let seed = project.scenes[index]
            .navigation()
            .map(|settings| settings.seed);
        let mut recorder = Self::new(project, scene, index, 0, seed)?;
        recorder.data.action_schema_version = LIVE_VERSION;
        recorder.data.initial_ui = scene.menu().map(|menu| menu.snapshot().saved);
        Ok(recorder)
    }

    pub fn live_step(&mut self, frame: InputFrame) -> Result<()> {
        ensure!(
            self.data.ticks < MAX_TICKS,
            "action recording reached the {MAX_TICKS}-tick limit"
        );
        self.push_frame(self.data.ticks, frame);
        self.data.ticks += 1;
        Ok(())
    }

    pub fn live_event(&mut self, input: RuntimeInput) -> Result<()> {
        ensure!(
            self.data.events.len() < MAX_EVENTS,
            "action recording reached the {MAX_EVENTS}-event limit"
        );
        self.data.events.push(TimedRuntimeInput {
            tick: self.data.ticks,
            input,
        });
        Ok(())
    }

    pub fn finish(self) -> Recording {
        self.data
    }
}

impl Recording {
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        ensure!(
            bytes.len() as u64 <= MAX_BYTES,
            "action recording exceeds 8 MiB"
        );
        let data: Self = serde_json::from_slice(bytes)?;
        data.validate()?;
        Ok(data)
    }

    pub fn encode(&self) -> Result<Vec<u8>> {
        self.validate()?;
        let bytes = serde_json::to_vec(self)?;
        ensure!(
            bytes.len() as u64 <= MAX_BYTES,
            "action recording exceeds 8 MiB"
        );
        Ok(bytes)
    }

    pub fn scene(&self) -> &str {
        &self.scene
    }

    fn validate(&self) -> Result<()> {
        let data = self;
        ensure!(
            matches!(data.action_schema_version, TRACE_VERSION | LIVE_VERSION),
            "unsupported action schema version {}",
            data.action_schema_version
        );
        ensure!(
            data.fixed_hz == FIXED_HZ,
            "action replay requires {} Hz, the engine uses {FIXED_HZ} Hz",
            data.fixed_hz
        );
        for hash in [&data.scenario_blake3, &data.bindings_blake3] {
            ensure!(
                hash.len() == 64
                    && hash
                        .bytes()
                        .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f')),
                "action replay has an invalid BLAKE3 fingerprint"
            );
        }
        ensure!(
            data.ticks <= MAX_TICKS,
            "input replay exceeds {MAX_TICKS} ticks"
        );
        let mut previous = None;
        for frame in &data.frames {
            ensure!(
                frame.tick < data.ticks && previous.is_none_or(|tick| frame.tick > tick),
                "action frame ticks must be strictly ordered and inside the replay"
            );
            previous = Some(frame.tick);
        }
        let mut previous = 0;
        for order in &data.navigation {
            ensure!(
                order.tick < data.ticks && order.tick >= previous,
                "navigation order ticks must be ordered and inside the replay"
            );
            previous = order.tick;
        }
        ensure!(
            data.events.len() <= MAX_EVENTS,
            "action recording exceeds {MAX_EVENTS} runtime events"
        );
        ensure!(
            data.action_schema_version == LIVE_VERSION
                || (data.events.is_empty() && data.initial_ui.is_none()),
            "runtime events require a live action recording"
        );
        ensure!(
            data.action_schema_version == TRACE_VERSION || data.navigation.is_empty(),
            "live navigation commands must use the runtime event timeline"
        );
        let mut previous = 0;
        for event in &data.events {
            ensure!(
                event.tick <= data.ticks && event.tick >= previous,
                "runtime event ticks must be ordered and inside the replay"
            );
            previous = event.tick;
        }
        Ok(())
    }

    pub fn run(
        self,
        project: &Project,
        index: usize,
        scene: &mut SceneRenderer,
        menu_dimensions: [f32; 2],
    ) -> Result<()> {
        self.run_elapsed(project, index, scene, menu_dimensions)
            .map(|_| ())
    }

    pub fn run_elapsed(
        mut self,
        project: &Project,
        index: usize,
        scene: &mut SceneRenderer,
        menu_dimensions: [f32; 2],
    ) -> Result<u32> {
        ensure!(
            self.scene == project.scenes[index].id,
            "action replay was recorded for scene {:?}",
            self.scene
        );
        if let Some(settings) = self.initial_ui.take() {
            let menu = scene
                .menu_mut()
                .context("recorded settings require a runtime menu")?;
            menu.use_replay_settings(settings)?;
            menu.layout(menu_dimensions, [0.0; 4])?;
        }
        ensure!(
            self.scenario_blake3 == scenario_hash(project, scene, index)?,
            "action replay scene or initial menu configuration differs from the recording"
        );
        if self.action_schema_version == LIVE_VERSION {
            let ticks = self.ticks;
            self.run_live(scene, menu_dimensions)?;
            return Ok(ticks);
        }
        let mut orders = self.navigation.into_iter().peekable();
        let mut frames = self.frames.into_iter().peekable();
        let mut carried = InputFrame::default();
        let definition = &project.scenes[index];
        let advance_scene = definition.has_game_components()
            || definition.has_luau_scripts()
            || scene.requires_input_tick_simulation();
        let mut scene_tick = 0;
        for tick in 0..self.ticks {
            while let Some(order) = orders.next_if(|order| order.tick == tick) {
                scene
                    .navigation_command(order.command)
                    .with_context(|| format!("navigation order at tick {tick}"))?;
            }
            let frame = frames
                .next_if(|frame| frame.tick == tick)
                .map_or(carried, |frame| frame.input);
            let gameplay = apply_replay_frame(&frame, scene)
                .with_context(|| format!("action frame at tick {tick}"))?;
            carried = frame.without_edges();
            if gameplay {
                if advance_scene {
                    advance_replay_tick(scene, scene_tick)?;
                }
                scene_tick += 1;
            }
        }
        Ok(scene_tick)
    }
    fn run_live(self, scene: &mut SceneRenderer, menu_dimensions: [f32; 2]) -> Result<()> {
        let mut events = self.events.into_iter().peekable();
        let mut frames = self.frames.into_iter().peekable();
        let mut carried = InputFrame::default();
        for tick in 0..=self.ticks {
            while let Some(event) = events.next_if(|item| item.tick == tick) {
                event
                    .input
                    .apply(scene, menu_dimensions)
                    .with_context(|| format!("runtime input before tick {tick}"))?;
            }
            if tick == self.ticks {
                break;
            }
            ensure!(
                !scene.menu().is_some_and(zeph_ui::menu::Menu::is_paused),
                "recorded gameplay tick {tick} while the runtime menu is paused"
            );
            let frame = frames
                .next_if(|item| item.tick == tick)
                .map_or(carried, |frame| frame.input);
            scene
                .apply_action_input(&frame)
                .with_context(|| format!("action frame at tick {tick}"))?;
            carried = frame.without_edges();
            advance_replay_tick(scene, tick)?;
        }
        Ok(())
    }
}

impl RuntimeInput {
    fn apply(self, scene: &mut SceneRenderer, menu_dimensions: [f32; 2]) -> Result<()> {
        match self {
            Self::Menu { input, viewport } => {
                let menu = scene
                    .menu_mut()
                    .context("recorded input requires a runtime menu")?;
                let dimensions = if let Some(viewport) = viewport {
                    ensure!(
                        viewport.size.into_iter().all(|side| side > 0)
                            && viewport.pixel_scale.is_finite(),
                        "invalid recorded menu viewport"
                    );
                    menu.set_pixel_scale(viewport.pixel_scale);
                    viewport.size.map(|side| side as f32)
                } else {
                    menu_dimensions
                };
                menu.layout(dimensions, [0.0; 4])?;
                match input {
                    RecordedInput::Actions { frame } => {
                        ensure!(
                            menu.route_frame(&frame)?,
                            "recorded action was not consumed by the runtime menu"
                        );
                    }
                    RecordedInput::Command { command } => {
                        menu.command(command)?;
                    }
                    RecordedInput::ClearPointers => menu.clear_pointers(),
                }
                if viewport.is_some() {
                    menu.set_pixel_scale(1.0);
                }
                scene.dispatch_gameplay_ui_actions()?;
                Ok(())
            }
            Self::Navigation { command } => scene.navigation_command(command),
            Self::RestoreDuel { snapshot } => scene.restore_duel(*snapshot),
            Self::NavigationPoint { point, intent } => scene.navigation_world_input(point, intent),
            Self::Orbit { yaw, pitch } => {
                ensure!(
                    yaw.is_finite() && pitch.is_finite(),
                    "invalid recorded orbit"
                );
                scene.orbit(yaw, pitch);
                Ok(())
            }
            Self::Zoom { distance_delta } => {
                ensure!(distance_delta.is_finite(), "invalid recorded zoom");
                scene.zoom(distance_delta);
                Ok(())
            }
            Self::ToggleProjection => {
                scene.toggle_projection();
                Ok(())
            }
        }
    }
}

pub fn apply_replay_frame(frame: &InputFrame, scene: &mut SceneRenderer) -> Result<bool> {
    if let Some(menu) = scene.menu_mut()
        && menu.route_frame(frame)?
    {
        scene.clear_script_action_input();
        scene.dispatch_gameplay_ui_actions()?;
        return Ok(false);
    }
    let gameplay = frame.context == zeph_input::Context::Gameplay;
    scene.apply_action_input(frame)?;
    Ok(gameplay)
}

pub fn advance_replay_tick(scene: &mut SceneRenderer, tick: u32) -> Result<()> {
    let elapsed = ((u64::from(tick) + 1) * 1_000_000_000).div_ceil(u64::from(FIXED_HZ));
    scene.advance_simulation(Duration::from_nanos(elapsed))
}

fn scenario_hash(project: &Project, scene: &SceneRenderer, index: usize) -> Result<String> {
    let definition = &project.scenes[index];
    let mut authored = serde_json::to_value(definition)?;
    if let Some(geometry) = authored["geometry"].as_object_mut() {
        geometry.remove("editor_states");
    }
    if definition.runtime_ui_mode() == crate::RuntimeUiMode::Inherit
        && let Some(root) = definition.effective_runtime_ui()
    {
        authored["runtime_ui"] = serde_json::to_value(root)?;
    }
    let scenario = (
        authored,
        definition.entities().map(|world| &world.entities),
        definition
            .runtime_ui_id()
            .and_then(|id| project.runtime_ui(id)),
        scene.menu().map(|menu| menu.snapshot()),
    );
    let catalog = project.gameplay_catalog();
    if (definition.has_luau_scripts() || scene.uses_wasm_catalog()) && !catalog.is_empty() {
        fingerprint(&(scenario, catalog))
    } else {
        fingerprint(&scenario)
    }
}

fn fingerprint(value: &impl Serialize) -> Result<String> {
    Ok(blake3::hash(&serde_json::to_vec(value)?)
        .to_hex()
        .to_string())
}
