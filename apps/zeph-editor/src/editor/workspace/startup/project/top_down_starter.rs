use std::{fs, path::Path};

use anyhow::{Context, Result};
use serde_json::Value;

use crate::editor::assets::starter_font_atlas;

const SCENE: &str = include_str!("top_down_starter/project.json");
const UI: &[u8] = include_bytes!("top_down_starter/ui.json");
const SPRITES: [(&str, &[u8], &[u8]); 4] = [
    (
        "relay-floor",
        include_bytes!("top_down_starter/relay-floor.png"),
        include_bytes!("top_down_starter/relay-floor.zasset"),
    ),
    (
        "relay-divider",
        include_bytes!("top_down_starter/relay-divider.png"),
        include_bytes!("top_down_starter/relay-divider.zasset"),
    ),
    (
        "relay-robot",
        include_bytes!("top_down_starter/relay-robot.png"),
        include_bytes!("top_down_starter/relay-robot.zasset"),
    ),
    (
        "relay-beacon",
        include_bytes!("top_down_starter/relay-beacon.png"),
        include_bytes!("top_down_starter/relay-beacon.zasset"),
    ),
];

pub(super) fn write_files(root: &Path) -> Result<Value> {
    let manifest = serde_json::from_str(SCENE).context("Read the Top-Down 2D template")?;
    for folder in ["assets/texture", "assets/ui"] {
        fs::create_dir(root.join(folder)).with_context(|| format!("Create {folder}"))?;
    }
    for (name, source, cooked) in SPRITES {
        let source_path = format!("source/{name}.png");
        let cooked_path = format!("assets/texture/{name}.zasset");
        fs::write(root.join(&source_path), source)
            .with_context(|| format!("Write {source_path}"))?;
        fs::write(root.join(&cooked_path), cooked)
            .with_context(|| format!("Write {cooked_path}"))?;
    }
    for (path, bytes) in [
        ("assets/texture/shaped-ui-font.zasset", starter_font_atlas()),
        ("assets/ui/relay-room.json", UI),
    ] {
        fs::write(root.join(path), bytes).with_context(|| format!("Write {path}"))?;
    }
    Ok(manifest)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::super::{Document, NewProject, Template};
    use super::*;
    use zeph_asset::AssetId;
    use zeph_input::{Key, Router};
    use zeph_render::{
        GameplayValue, Project, SceneRenderer, action_replay::advance_replay_tick,
        editing::CameraProjection,
    };
    use zeph_rhi::Extent;
    use zeph_schedule::FIXED_HZ;
    use zeph_ui::{Direction, Layer, menu::Command};

    const START: &str = "Reach the amber relay";
    const FINISH: &str = "Relay reached! Pause to restart";
    const SPAWN: [f32; 2] = [-2.3, -0.5];

    fn assert_status(
        project: &Project,
        renderer: &mut SceneRenderer,
        tick: u32,
        expected: &str,
    ) -> Result<()> {
        let time =
            Duration::from_nanos((u64::from(tick) * 1_000_000_000).div_ceil(FIXED_HZ.into()));
        renderer.frame_at_current_pose(
            project,
            Extent {
                width: 960,
                height: 540,
            },
            time,
        )?;
        let gameplay = renderer.gameplay_values().unwrap();
        assert_eq!(
            gameplay["finish_status"],
            GameplayValue::Text(expected.into())
        );
        let hud = renderer.menu().unwrap().ui().document();
        assert_eq!(
            hud.nodes.iter().find(|node| node.id == 2).unwrap().text,
            expected
        );
        Ok(())
    }

    fn complete_room(project: &Project, renderer: &mut SceneRenderer) -> Result<()> {
        let mut input = Router::new(project.input_map())?;
        let mut tick = 0;
        for (key, steps) in [(Key::D, 55), (Key::S, 19), (Key::D, 50), (Key::W, 18)] {
            input.keyboard_button(key, true, Default::default())?;
            for _ in 0..steps {
                renderer.apply_action_input(&input.next_tick())?;
                advance_replay_tick(renderer, tick)?;
                tick += 1;
            }
            input.keyboard_button(key, false, Default::default())?;
            if tick == 55 {
                let [x, y] = renderer.physics_2d_snapshot().unwrap().bodies[0].position;
                assert!((-0.65..-0.61).contains(&x), "robot stopped at {x}");
                assert!((y - SPAWN[1]).abs() < 1e-5);
                assert_status(project, renderer, tick, START)?;
            }
        }
        assert_status(project, renderer, tick, FINISH)
    }

    #[test]
    fn top_down_starter_reopens_and_can_finish_again_after_restart() -> Result<()> {
        let parent = tempfile::tempdir()?;
        let folder = parent.path().join("Relay Room");
        let draft = NewProject {
            template: Template::TopDown2d,
            ..NewProject::test_draft("Relay Room", &folder)
        };
        draft.create()?;
        let (_, reopened) = Document::load(&folder)?;
        let scene = reopened.inspect_scene("main")?;
        assert_eq!(
            scene.camera_projection(),
            Some(CameraProjection::Orthographic)
        );
        assert_eq!(scene.scene.cameras.play.as_deref(), Some("room-camera"));
        assert!(!reopened.is_dirty());
        assert!(!folder.join("assets/script").exists());
        assert_eq!(
            fs::read(folder.join("assets/texture/shaped-ui-font.zasset"))?.as_slice(),
            starter_font_atlas()
        );
        for (name, _, _) in SPRITES {
            assert!(folder.join(format!("source/{name}.png")).is_file());
        }

        let project = reopened.project();
        let index = project.scene_index(None)?;
        let mut renderer = SceneRenderer::new(project, index)?;
        assert_status(project, &mut renderer, 0, START)?;
        complete_room(project, &mut renderer)?;

        let menu = renderer.menu_mut().unwrap();
        menu.allow_host_actions([AssetId::parse("scene/restart")?]);
        menu.command(Command::Pause)?;
        menu.layout([960.0, 540.0], [0.0; 4])?;
        menu.command(Command::Navigate {
            direction: Direction::Down,
        })?;
        menu.command(Command::Activate)?;
        let actions = menu.drain_host_actions();
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].0, Layer::Pause);
        assert_eq!(actions[0].1.as_str(), "scene/restart");

        let mut restarted = SceneRenderer::new(project, index)?;
        restarted.continue_gameplay_from(&renderer);
        assert_eq!(
            restarted.physics_2d_snapshot().unwrap().bodies[0].position,
            SPAWN
        );
        assert_status(project, &mut restarted, 0, START)?;
        complete_room(project, &mut restarted)
    }
}
