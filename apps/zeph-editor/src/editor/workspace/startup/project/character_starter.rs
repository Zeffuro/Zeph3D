use std::{fs, path::Path};

use anyhow::{Context, Result};
use serde_json::Value;

const SCENE: &str = include_str!("character_starter/project.json");
const UI: &[u8] = include_bytes!("character_starter/ui.json");
const PICKUP: &[u8] = include_bytes!("character_starter/collect-pickup.luau");
const FONT: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../projects/showcase/assets/texture/canvas-font.zasset"
));
const FONT_SOURCE: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../crates/zeph-text/fonts/canvas-font.png"
));
const BEACON: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../projects/showcase/assets/mesh/beacon.zasset"
));
const BEACON_GLTF: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../projects/showcase/source/beacon.gltf"
));
const BEACON_BIN: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../projects/showcase/source/beacon.bin"
));

pub(super) fn write_files(root: &Path, jump_enabled: bool) -> Result<Value> {
    let mut manifest: Value =
        serde_json::from_str(SCENE).context("Read the Character Starter manifest")?;
    manifest["scenes"][0]["geometry"]["character"]["motor"]["jump_enabled"] = jump_enabled.into();
    for folder in [
        "assets/mesh",
        "assets/script",
        "assets/texture",
        "assets/ui",
    ] {
        fs::create_dir(root.join(folder)).with_context(|| format!("Create {folder}"))?;
    }
    for (path, bytes) in [
        ("assets/mesh/beacon.zasset", BEACON),
        ("assets/script/collect-pickup.luau", PICKUP),
        ("assets/texture/canvas-font.zasset", FONT),
        ("assets/ui/course.json", UI),
        ("source/canvas-font.png", FONT_SOURCE),
        ("source/beacon.gltf", BEACON_GLTF),
        ("source/beacon.bin", BEACON_BIN),
    ] {
        fs::write(root.join(path), bytes).with_context(|| format!("Write {path}"))?;
    }
    Ok(manifest)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::super::{NewProject, Template};
    use super::*;
    use zeph_asset::AssetId;
    use zeph_input::{Key, Router};
    use zeph_render::{
        CharacterTriggerPhase as Phase, EntityTransform, EntityVisual, GameplayValue, Project,
        SceneRenderer,
        components::LUAU_SCRIPT_ID,
        editing::{EditCommand, EditSession},
        script_properties::{ScriptValue, override_key},
    };
    use zeph_rhi::Extent;
    use zeph_ui::{Direction, Layer, menu::Command};

    fn step(
        project: &Project,
        renderer: &mut SceneRenderer,
        input: &mut Router,
        tick: u64,
    ) -> Result<()> {
        renderer.apply_input(&input.next_tick().players[0])?;
        let time = Duration::from_nanos((tick * 1_000_000_000).div_ceil(60));
        renderer.frame_at_current_pose(
            project,
            Extent {
                width: 640,
                height: 480,
            },
            time,
        )?;
        Ok(())
    }

    fn assert_pickup_score(renderer: &SceneRenderer, count: i32) -> Result<()> {
        assert_eq!(renderer.gameplay_integer("score"), Some(count));
        let nodes = &renderer
            .menu()
            .context("missing starter HUD")?
            .ui()
            .document()
            .nodes;
        let text = |id| {
            nodes
                .iter()
                .find(|node| node.id == id)
                .map(|node| node.text.as_str())
        };
        assert_eq!(text(9), Some(format!("Pickups: {count}").as_str()));
        let hint = match count {
            0 => "CROSS BOTH PADS",
            1 => "FIND THE OTHER PICKUP",
            _ => "ACTIVATE THE BEACON",
        };
        assert_eq!(text(4), Some(hint));
        let (state, _) = renderer
            .behavior_machine_status("course-objective")
            .context("missing course objective state")?;
        assert_eq!(state, hint);
        let values = renderer
            .gameplay_values()
            .context("missing starter variables")?;
        assert_eq!(values["found_pickup"], GameplayValue::Toggle(count > 0));
        Ok(())
    }

    #[test]
    fn third_person_starter_walks_in_the_orbited_camera_direction() -> Result<()> {
        let parent = tempfile::tempdir()?;
        let draft = NewProject {
            template: Template::Character {
                jump_enabled: false,
            },
            ..NewProject::test_draft("Orbit and walk", &parent.path().join("course"))
        };
        let (_, session) = draft.create()?;
        let project = session.project();
        for (key, sign) in [(Key::J, -1.0), (Key::L, 1.0)] {
            let mut renderer = SceneRenderer::new(project, project.scene_index(None)?)?;
            let mut input = Router::new(project.input_map())?;
            input.keyboard_button(key, true, Default::default())?;
            for tick in 1..=45 {
                step(project, &mut renderer, &mut input, tick)?;
            }
            input.keyboard_button(key, false, Default::default())?;
            let before = renderer.character_snapshot().context("missing player")?;
            let [x, _, z] = before.feet;
            assert!(
                sign * (before.camera_target[0] - before.camera_eye[0]) > 4.0,
                "{before:?}"
            );
            input.keyboard_button(Key::W, true, Default::default())?;
            for tick in 46..=60 {
                step(project, &mut renderer, &mut input, tick)?;
            }
            let after = renderer.character_snapshot().context("missing player")?;
            assert!(sign * (after.feet[0] - x) > 0.6, "{after:?}");
            assert!((after.feet[2] - z).abs() < 0.04, "{after:?}");
        }
        Ok(())
    }

    #[test]
    fn third_person_starter_jump_requires_opt_in() -> Result<()> {
        let parent = tempfile::tempdir()?;
        for (folder, jump_enabled) in [("default", false), ("with-jump", true)] {
            let draft = NewProject {
                template: Template::Character { jump_enabled },
                ..NewProject::test_draft("Space input", &parent.path().join(folder))
            };
            let (_, session) = draft.create()?;
            let project = session.project();
            let mut renderer = SceneRenderer::new(project, project.scene_index(None)?)?;
            let mut input = Router::new(project.input_map())?;
            for tick in 1..=12 {
                step(project, &mut renderer, &mut input, tick)?;
            }
            let settled = renderer.character_snapshot().context("missing player")?;
            assert!(settled.grounded, "{settled:?}");
            let ground_y = settled.feet[1];

            input.keyboard_button(Key::Space, true, Default::default())?;
            for tick in 13..=18 {
                step(project, &mut renderer, &mut input, tick)?;
                let character = renderer.character_snapshot().context("missing player")?;
                assert_eq!(character.grounded, !jump_enabled, "{character:?}");
                if jump_enabled {
                    assert!(character.feet[1] > ground_y, "{character:?}");
                } else {
                    assert!((character.feet[1] - ground_y).abs() < 1e-4, "{character:?}");
                }
            }
        }
        Ok(())
    }

    #[test]
    fn new_character_starter_opens_and_plays_the_staged_course() -> Result<()> {
        let parent = tempfile::tempdir()?;
        let folder = parent.path().join("My Course");
        let draft = NewProject {
            template: Template::Character {
                jump_enabled: false,
            },
            ..NewProject::test_draft("My Course", &folder)
        };
        let error = draft.create_after(|| anyhow::bail!("preparation failed"));
        assert!(error.is_err());
        assert_eq!(fs::read_dir(parent.path())?.count(), 0);

        let (document, session) = draft.create()?;
        let project = session.project();
        assert_eq!(document.root(), folder);
        assert_eq!(project.title, "My Course");
        assert!(project.project_id().is_some());
        assert!(!session.is_dirty());
        assert!(folder.join("source/canvas-font.png").is_file());
        assert_eq!(
            fs::read(folder.join("assets/script/collect-pickup.luau"))?,
            PICKUP
        );
        let index = project.scene_index(None)?;
        assert_eq!(project.scenes[index].id, "course");
        let geometry = project.scenes[index]
            .entities()
            .context("missing course entities")?;
        let source = AssetId::parse("script/collect-pickup")?;
        let trigger_key = override_key(&source, "trigger_id");
        for (id, trigger) in [
            ("first-pickup", "first-trigger"),
            ("second-pickup", "second-trigger"),
        ] {
            let pickup = geometry
                .entities
                .iter()
                .find(|entity| entity.id == id)
                .context("missing pickup")?;
            assert!(matches!(
                &pickup.visual,
                Some(EntityVisual::Mesh { material: Some(material), .. }) if material == "course-gold"
            ));
            let component = pickup
                .components
                .get(LUAU_SCRIPT_ID)
                .context("missing pickup script")?;
            assert_eq!(component.fields()["source"].as_str(), Some(source.as_str()));
            assert_eq!(
                serde_json::from_value::<ScriptValue>(component.fields()[&trigger_key].clone())?,
                ScriptValue::Entity(Some(trigger.into()))
            );
        }
        let mut renderer = SceneRenderer::new(project, index)?;
        let menu = renderer.menu_mut().context("missing starter HUD")?;
        let guide = Layer::named("course-guide")?;
        for extent in [[640.0, 480.0], [960.0, 600.0]] {
            menu.layout(extent, [0.0; 4])?;
            assert_eq!(menu.snapshot().layer, Layer::Hud);
            let label = menu
                .ui()
                .items()
                .iter()
                .find(|item| item.id == 9)
                .context("score label is not laid out")?;
            assert_eq!(label.rect.intersect(label.clip), label.rect);
        }
        menu.command(Command::Pause)?;
        for expected in [14, 16] {
            menu.command(Command::Navigate {
                direction: Direction::Down,
            })?;
            assert_eq!(menu.snapshot().focus, Some(expected));
        }
        menu.command(Command::Activate)?;
        assert_eq!(
            (menu.snapshot().layer, menu.snapshot().focus),
            (guide, Some(36))
        );
        assert!(menu.is_paused() && menu.captures_gameplay());
        for extent in [[640.0, 480.0], [960.0, 600.0]] {
            menu.layout(extent, [0.0; 4])?;
            assert!(menu.ui().items().iter().all(|item| item.layer == guide));
            let back = menu
                .ui()
                .items()
                .iter()
                .find(|item| item.id == 36)
                .context("missing guide Back button")?;
            assert_eq!(back.rect.intersect(back.clip), back.rect);
        }
        menu.command(Command::Activate)?;
        assert_eq!(
            (menu.snapshot().layer, menu.snapshot().focus),
            (Layer::Pause, Some(16))
        );
        menu.command(Command::Back)?;
        assert_eq!(menu.snapshot().layer, Layer::Hud);
        assert_pickup_score(&renderer, 0)?;

        let mut input = Router::new(project.input_map())?;
        input.keyboard_button(Key::W, true, Default::default())?;
        let mut events = Vec::new();
        let mut score = 0;
        for tick in 0..90 {
            if tick == 29 || tick == 30 {
                input.keyboard_button(Key::E, tick == 29, Default::default())?;
            }
            step(project, &mut renderer, &mut input, tick + 1)?;
            let character = renderer.character_snapshot().context("missing player")?;
            events.extend_from_slice(character.trigger_events);
            score += character
                .trigger_events
                .iter()
                .filter(|event| event.phase == Phase::Entered)
                .count() as i32;
            assert_pickup_score(&renderer, score)?;
        }
        assert_eq!(
            events
                .iter()
                .map(|event| (event.trigger.as_ref(), event.phase))
                .collect::<Vec<_>>(),
            [
                ("first-trigger", Phase::Entered),
                ("first-trigger", Phase::Interacted),
                ("first-trigger", Phase::Exited),
                ("second-trigger", Phase::Entered),
                ("second-trigger", Phase::Exited),
            ]
        );
        assert_pickup_score(&renderer, 2)?;
        input.keyboard_button(Key::W, false, Default::default())?;
        input.keyboard_button(Key::E, true, Default::default())?;
        step(project, &mut renderer, &mut input, 91)?;
        let character = renderer.character_snapshot().context("missing player")?;
        assert_eq!(character.last_interaction, Some("checkpoint"));
        assert_eq!(character.checkpoint[2], -3.0);

        input.keyboard_button(Key::E, false, Default::default())?;
        input.keyboard_button(Key::R, true, Default::default())?;
        step(project, &mut renderer, &mut input, 92)?;
        let character = renderer.character_snapshot().context("missing player")?;
        assert_eq!(character.respawns, 1);
        assert!(
            character
                .feet
                .into_iter()
                .zip(character.checkpoint)
                .all(|(feet, checkpoint)| (feet - checkpoint).abs() < 1e-4)
        );
        assert_pickup_score(&renderer, 2)?;

        input.keyboard_button(Key::R, false, Default::default())?;
        input.keyboard_button(Key::S, true, Default::default())?;
        let mut reentered = Vec::new();
        for tick in 93..=182 {
            step(project, &mut renderer, &mut input, tick)?;
            let character = renderer.character_snapshot().context("missing player")?;
            reentered.extend(
                character
                    .trigger_events
                    .iter()
                    .filter(|event| event.phase == Phase::Entered)
                    .map(|event| event.trigger.clone()),
            );
            assert_pickup_score(&renderer, 2)?;
        }
        assert_eq!(
            reentered.iter().map(|id| id.as_ref()).collect::<Vec<_>>(),
            ["second-trigger", "first-trigger"]
        );
        assert!(renderer.entity_script_faults().next().is_none());
        assert_pickup_score(&SceneRenderer::new(project, index)?, 0)?;
        let mut authored = SceneRenderer::authored(project, index)?;
        assert!(authored.set_particle_preview(Some(("checkpoint-sparks", 45))));
        let frame = authored.frame_at_current_pose(
            project,
            Extent {
                width: 960,
                height: 600,
            },
            Duration::ZERO,
        )?;
        assert!(frame.particle_count() > 0);
        Ok(())
    }

    fn course_with_pickup_duplicate(path: &Path) -> Result<EditSession> {
        let draft = NewProject {
            template: Template::Character {
                jump_enabled: false,
            },
            ..NewProject::test_draft("Extra Pickup", path)
        };
        let (_, mut session) = draft.create()?;
        session.execute(EditCommand::DuplicateEntities {
            scene: "course".into(),
            entities: vec!["second-pickup-group".into()],
        })?;
        Ok(session)
    }

    #[test]
    fn third_person_starter_pickup_duplicate_tracks_its_own_trigger() -> Result<()> {
        let parent = tempfile::tempdir()?;
        let mut session = course_with_pickup_duplicate(&parent.path().join("course"))?;
        session.execute(EditCommand::SetEntityTransform {
            scene: "course".into(),
            entity: "second-pickup-group-copy".into(),
            transform: EntityTransform {
                translation: [0.0, 0.0, -2.6],
                ..Default::default()
            },
        })?;

        let project = session.project();
        let index = project.scene_index(None)?;
        let geometry = project.scenes[index]
            .entities()
            .context("missing course entities")?;
        let pickup = geometry
            .entities
            .iter()
            .find(|entity| entity.id == "second-pickup-copy")
            .context("missing duplicated pickup visual")?;
        let component = pickup
            .components
            .get(LUAU_SCRIPT_ID)
            .context("missing duplicated pickup script")?;
        let trigger_key = override_key(&AssetId::parse("script/collect-pickup")?, "trigger_id");
        assert_eq!(
            serde_json::from_value::<ScriptValue>(component.fields()[&trigger_key].clone())?,
            ScriptValue::Entity(Some("second-trigger-copy".into()))
        );

        assert_duplicate_pickups(project, [15, 53, 74])
    }

    #[test]
    fn third_person_starter_counts_overlapping_pickups_and_advances_the_objective() -> Result<()> {
        let parent = tempfile::tempdir()?;
        let session = course_with_pickup_duplicate(&parent.path().join("course"))?;
        assert_duplicate_pickups(session.project(), [15, 53, 53])
    }

    fn assert_duplicate_pickups(project: &Project, ticks: [u64; 3]) -> Result<()> {
        let mut renderer = SceneRenderer::new(project, project.scene_index(None)?)?;
        let mut input = Router::new(project.input_map())?;
        input.keyboard_button(Key::W, true, Default::default())?;
        let mut entered = Vec::new();
        for tick in 1..=90 {
            step(project, &mut renderer, &mut input, tick)?;
            let character = renderer.character_snapshot().context("missing player")?;
            entered.extend(
                character
                    .trigger_events
                    .iter()
                    .filter(|event| event.phase == Phase::Entered)
                    .map(|event| (tick, event.trigger.clone())),
            );
            assert_pickup_score(&renderer, entered.len() as i32)?;
        }
        assert_eq!(
            entered
                .iter()
                .map(|(tick, id)| (*tick, id.as_ref()))
                .collect::<Vec<_>>(),
            [
                (ticks[0], "first-trigger"),
                (ticks[1], "second-trigger"),
                (ticks[2], "second-trigger-copy"),
            ]
        );
        assert!(renderer.entity_script_faults().next().is_none());
        Ok(())
    }
}
