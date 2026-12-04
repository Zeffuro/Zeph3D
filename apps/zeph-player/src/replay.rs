use std::{
    fs::{self, File},
    io::{Read, Write},
    path::Path,
};

use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use zeph_input::{Event, Router};
use zeph_render::action_replay::{self, MAX_TICKS, Recorder, Recording, advance_replay_tick};
use zeph_render::{NavigationCommand, Project, SceneRenderer};

use crate::{args::Args, capture::CANVAS, input::apply_tick};

#[cfg(test)]
mod normalized;

const MAX_BYTES: u64 = 1024 * 1024;

enum ReplayFile {
    Physical(Replay),
    Actions(Recording),
}

#[derive(Deserialize)]
struct Header {
    action_schema_version: Option<u32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Replay {
    ticks: u32,
    events: Vec<TimedEvent>,
    #[serde(default)]
    seed: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TimedEvent {
    tick: u32,
    event: ReplayEvent,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum ReplayEvent {
    Input(Event),
    Navigation(NavigationEvent),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NavigationEvent {
    navigation: NavigationCommand,
}

pub(super) struct Playback {
    pub scene: SceneRenderer,
    pub ticks: u32,
}

pub(super) fn run(args: &Args, project: &Project, path: &Path) -> Result<Playback> {
    let index = project.scene_index(args.scene.as_deref())?;
    let definition = &project.scenes[index];
    let replay =
        ReplayFile::load(path).with_context(|| format!("read input replay {}", path.display()))?;
    let (ticks, seed) = match &replay {
        ReplayFile::Physical(replay) => (replay.ticks, replay.seed),
        ReplayFile::Actions(replay) => (replay.ticks, replay.seed),
    };
    ensure!(
        seed == definition.navigation().map(|board| board.seed),
        "input replay seed does not match the scene; a navigation board requires its authored seed"
    );
    let mut scene = args.make_scene(project, index)?;
    ensure!(
        scene.supports_action_replay(project)
            || (definition.has_luau_scripts() && matches!(replay, ReplayFile::Actions(_))),
        "scene {} does not support replay",
        definition.id
    );
    if let Some(menu) = scene.menu_mut() {
        menu.layout([CANVAS.width as f32, CANVAS.height as f32], [0.0; 4])?;
    }
    let scene_ticks = match replay {
        ReplayFile::Physical(replay) => {
            if let Some(output) = &args.record_action_replay {
                ensure!(
                    !output.try_exists()?,
                    "action recording destination already exists: {}",
                    output.display()
                );
            }
            let mut recorder = args
                .record_action_replay
                .as_ref()
                .map(|_| Recorder::new(project, &scene, index, ticks, seed))
                .transpose()?;
            let scene_ticks = replay.run(project, &mut scene, recorder.as_mut())?;
            if let Some((recorder, output)) = recorder.zip(args.record_action_replay.as_deref()) {
                save_recording(&recorder.finish(), output)?;
            }
            scene_ticks
        }
        ReplayFile::Actions(replay) => {
            ensure!(
                args.record_action_replay.is_none(),
                "--record-action-replay expects a physical event replay"
            );
            replay.run_elapsed(
                project,
                index,
                &mut scene,
                [CANVAS.width as f32, CANVAS.height as f32],
            )?
        }
    };
    if let Some(board) = scene.navigation_snapshot() {
        println!("Navigation {}", serde_json::to_string(&board)?);
    } else if let Some(physics) = scene
        .physics_2d_snapshot()
        .filter(|_| scene.has_movement_2d())
    {
        println!("Physics2D {}", serde_json::to_string(&physics)?);
    } else if let Some(duel) = scene.duel_report()? {
        println!("Duel {}", serde_json::to_string(&duel)?);
    } else if let Some([x, z]) = scene.input_position() {
        println!(
            "Input replay {}: tick={} position=[{x},{z}]",
            definition.id, ticks
        );
    } else if definition.has_game_components()
        || definition.has_luau_scripts()
        || scene.requires_input_tick_simulation()
    {
        println!("Game component replay {}: tick={ticks}", definition.id);
    } else {
        ensure!(scene.menu().is_some(), "missing input actor");
        println!("UI replay {}: tick={ticks}", definition.id);
    }
    if let Some(character) = scene.character_snapshot() {
        println!("Character {}", serde_json::to_string(&character)?);
    }
    if let Some(bodies) = scene.rigid_bodies_3d_report() {
        println!("Rigid Bodies 3D {}", serde_json::to_string(&bodies)?);
    }
    if let Some(motors) = scene.spatial_motor_snapshots() {
        println!("Character Motors 3D {}", serde_json::to_string(&motors)?);
    }
    if let Some(values) = scene.gameplay_integer_snapshot() {
        println!("Gameplay {}", serde_json::to_string(&values)?);
    }
    if let Some(values) = scene.gameplay_values() {
        println!("GameplayValues {}", serde_json::to_string(&*values)?);
    }
    if let Some(menu) = scene.menu() {
        println!("Runtime UI {}", serde_json::to_string(&menu.snapshot())?);
    }
    if let Some(machines) = scene.animation_machine_report()? {
        println!("Animation State Machines {machines}");
    }
    Ok(Playback {
        scene,
        ticks: scene_ticks,
    })
}

pub(super) fn save_recording(recording: &Recording, path: &Path) -> Result<()> {
    let bytes = recording.encode()?;
    let mut file = tempfile::NamedTempFile::new_in(crate::capture::parent(path))?;
    file.write_all(&bytes)?;
    file.as_file().sync_all()?;
    file.persist_noclobber(path)
        .with_context(|| format!("install action recording {}", path.display()))?;
    Ok(())
}

impl ReplayFile {
    fn load(path: &Path) -> Result<Self> {
        let metadata = fs::metadata(path)?;
        ensure!(metadata.is_file(), "input replay must be a regular file");
        ensure!(
            metadata.len() <= action_replay::MAX_BYTES,
            "input replay exceeds 8 MiB"
        );
        let mut bytes = Vec::new();
        File::open(path)?
            .take(action_replay::MAX_BYTES + 1)
            .read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() as u64 <= action_replay::MAX_BYTES,
            "input replay exceeds 8 MiB"
        );
        let header: Header = serde_json::from_slice(&bytes)?;
        if header.action_schema_version.is_some() {
            return Ok(Self::Actions(Recording::parse(&bytes)?));
        }
        ensure!(
            bytes.len() as u64 <= MAX_BYTES,
            "physical input replay exceeds 1 MiB"
        );
        Ok(Self::Physical(Replay::parse(&bytes)?))
    }
}

impl Replay {
    fn run(
        self,
        project: &Project,
        scene: &mut SceneRenderer,
        mut recorder: Option<&mut Recorder>,
    ) -> Result<u32> {
        let mut router = if scene.has_duel() {
            Router::for_local_duel(project.input_map())?
        } else {
            Router::new(project.input_map())?
        };
        if let Some(menu) = scene.menu() {
            menu.sync_router(&mut router)?;
        }
        let mut events = self.events.into_iter().peekable();
        let definition = &project.scenes[scene.scene_index()];
        let advance_scene = definition.has_game_components()
            || definition.has_luau_scripts()
            || scene.requires_input_tick_simulation();
        let mut scene_tick = 0;
        for tick in 0..self.ticks {
            while let Some(event) = events.next_if(|event| event.tick == tick) {
                match event.event {
                    ReplayEvent::Input(input) => router.event(input),
                    ReplayEvent::Navigation(order) => {
                        if let Some(recorder) = &mut recorder {
                            recorder.push_order(tick, order.navigation.clone());
                        }
                        scene.navigation_command(order.navigation)
                    }
                }
                .with_context(|| format!("input replay event at tick {tick}"))?;
            }
            let (input, gameplay) = apply_tick(&mut router, scene)?;
            if let Some(recorder) = &mut recorder {
                recorder.push_frame(tick, input);
            }
            if gameplay {
                if advance_scene {
                    advance_replay_tick(scene, scene_tick)?;
                }
                scene_tick += 1;
            }
        }
        Ok(scene_tick)
    }

    fn parse(bytes: &[u8]) -> Result<Self> {
        let replay: Self = serde_json::from_slice(bytes)?;
        ensure!(
            replay.ticks <= MAX_TICKS,
            "input replay exceeds {MAX_TICKS} ticks"
        );
        let mut previous = 0;
        for event in &replay.events {
            ensure!(
                event.tick >= previous && event.tick < replay.ticks,
                "input replay events must be ordered within ticks 0 to {}",
                replay.ticks.saturating_sub(1)
            );
            previous = event.tick;
        }
        Ok(replay)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;

    #[test]
    fn replay_opens_settings_in_a_ui_only_project() -> Result<()> {
        let project = Project::read_manifest(
            br#"{
                "version":1,"title":"Menu replay","default_scene":"main",
                "scenes":[{"id":"main","title":"Menu","background":[0,0,0],
                    "geometry":{"type":"entities","entities":[]},
                    "runtime_ui":{"document":"ui/menu","font":"texture/canvas-font"}}],
                "runtime_ui_overrides":{"ui/menu":{"schema_version":3,"startup_layer":"title",
                    "layers":[{"layer":"title","focus":1},{"layer":"settings","focus":2}],
                    "nodes":[
                        {"id":1,"layer":"title","text":"Settings",
                            "kind":{"type":"button","intent":"open_settings"}},
                        {"id":2,"layer":"settings","text":"Cancel",
                            "kind":{"type":"button","intent":"cancel_settings"}}
                    ]}}
            }"#
            .as_slice(),
        )?;
        let dir = tempfile::tempdir()?;
        let physical = dir.path().join("physical.json");
        let actions = dir.path().join("actions.json");
        fs::write(
            &physical,
            br#"{"ticks":2,"events":[
                {"tick":0,"event":{"type":"button","device":{"kind":"keyboard","id":0},
                    "control":{"keyboard":"enter"},"pressed":true}},
                {"tick":1,"event":{"type":"button","device":{"kind":"keyboard","id":0},
                    "control":{"keyboard":"enter"},"pressed":false}}
                ]}"#,
        )?;
        let args = Args::parse(
            [
                OsString::from("--scene"),
                OsString::from("main"),
                OsString::from("--input-replay"),
                physical.clone().into_os_string(),
                OsString::from("--record-action-replay"),
                actions.clone().into_os_string(),
            ]
            .into_iter(),
        )?
        .unwrap();
        let playback = run(&args, &project, &physical)?;
        assert_eq!(playback.ticks, 0);
        assert!(playback.scene.input_position().is_none());
        assert_eq!(
            playback.scene.menu().unwrap().snapshot().layer,
            zeph_ui::Layer::Settings
        );

        let recorded_args = Args::parse(
            [
                OsString::from("--scene"),
                OsString::from("main"),
                OsString::from("--input-replay"),
                actions.clone().into_os_string(),
            ]
            .into_iter(),
        )?
        .unwrap();
        let recorded = run(&recorded_args, &project, &actions)?;
        assert_eq!(recorded.ticks, playback.ticks);
        assert_eq!(
            recorded.scene.menu().unwrap().snapshot().layer,
            zeph_ui::Layer::Settings
        );
        Ok(())
    }

    #[test]
    fn replay_rejects_reordered_and_out_of_range_events() {
        let parse = |first, second| {
            Replay::parse(
                format!(
                    r#"{{"ticks":3,"events":[
                        {{"tick":{first},"event":{{"type":"button","device":{{"kind":"keyboard","id":0}},"control":{{"keyboard":"d"}},"pressed":true}}}},
                        {{"tick":{second},"event":{{"type":"button","device":{{"kind":"keyboard","id":0}},"control":{{"keyboard":"d"}},"pressed":false}}}}
                    ]}}"#
                )
                .as_bytes(),
            )
        };
        assert!(parse(0, 0).is_ok());
        assert!(parse(0, 2).is_ok());
        assert!(parse(2, 1).is_err());
        assert!(parse(0, 3).is_err());
        assert!(Replay::parse(br#"{"ticks":36001,"events":[]}"#).is_err());
    }

    #[test]
    fn replay_owns_the_tick_count_and_accepts_one_image_capture() -> Result<()> {
        let parse = |values: &[&str]| Args::parse(values.iter().map(OsString::from));
        let flags = ["--input-replay", "events.json", "--scene", "input-workshop"];
        assert!(parse(&flags[..2]).is_err());
        assert!(parse(&[flags.as_slice(), &["--capture", "frame.png"]].concat())?.is_some());
        for conflict in [
            &["--capture", "frame.png", "--capture-tick", "1"][..],
            &["--capture-all", "out"],
            &["--frames", "2"],
            &["--list-scenes"],
            &["--input-replay", "another.json"],
        ] {
            assert!(parse(&[flags.as_slice(), conflict].concat()).is_err());
        }
        assert!(parse(&["--record-action-replay", "actions.json"]).is_err());
        let recording = [
            "--scene",
            "input-workshop",
            "--record-action-replay",
            "actions.json",
        ];
        assert!(parse(&recording)?.is_some());
        assert!(parse(&[recording.as_slice(), &["--capture", "frame.png"]].concat()).is_err());
        assert!(
            parse(
                &[
                    flags.as_slice(),
                    &["--record-action-replay", "actions.json"]
                ]
                .concat()
            )?
            .is_some()
        );
        Ok(())
    }
}
