use std::{
    collections::BTreeSet,
    path::PathBuf,
    time::{Duration, Instant},
};

use zeph_asset::AssetId;
use zeph_input::{Key, Router};
use zeph_render::{
    GameplayValue, Project, SceneRenderer,
    action_replay::{advance_replay_tick, apply_replay_frame},
    editing::EditCommand,
};
use zeph_rhi::Extent;
use zeph_schedule::FIXED_HZ;
use zeph_ui::{Direction, Layer, menu::Command};

use super::{
    super::{Document, NewProject, PROJECT_MANIFEST, Template, create_project},
    *,
};
use crate::editor::assets::AssetBrowser;

const START: &str = "Walk to the red flag with WASD";
const FINISH: &str = "Flag reached! Pause to restart";
const EXTENT: Extent = Extent {
    width: 960,
    height: 540,
};

#[test]
fn paper_grove_selection_preserves_the_new_project_draft() {
    let mut draft = NewProject {
        name: "My trail".into(),
        folder: "My folder".into(),
        template: Template::Character { jump_enabled: true },
        git: true,
        ..Default::default()
    };
    draft.choose_paper_grove();
    assert!(matches!(draft.template, Template::PaperGrove));
    assert_eq!(draft.name, "My trail");
    assert_eq!(draft.folder, "My folder");
    assert!(draft.git);
    draft.choose_template(Template::Blank2d);
    draft.choose_template(Template::Character {
        jump_enabled: false,
    });
    assert!(matches!(
        draft.template,
        Template::Character { jump_enabled: true }
    ));
}

#[test]
fn paper_grove_copy_keeps_the_runtime_assets_and_editable_source_mappings() -> Result<()> {
    let parent = tempfile::tempdir()?;
    let root = parent.path().join("Study Trail");
    let mut draft = NewProject::test_draft("Study Trail", &root);
    draft.choose_paper_grove();
    let (document, session) = draft.create()?;
    assert_eq!(document.path(), root.join(PROJECT_MANIFEST));
    assert_eq!(session.project().title, "Study Trail");
    assert_eq!(session.inspect().default_scene, "trail");
    assert!(session.project().scene_documents().is_split());
    assert!(session.project().project_id().is_some());
    assert!(!session.is_dirty());
    assert_eq!(
        session
            .project()
            .asset_ids()
            .map(AssetId::as_str)
            .collect::<BTreeSet<_>>(),
        BTreeSet::from([
            "mesh/grove-rock",
            "mesh/waystation-block",
            "texture/grove-red-flag",
            "texture/grove-walker-idle",
            "texture/grove-walker-step-a",
            "texture/grove-walker-step-b",
            "texture/shaped-ui-font",
            "texture/tree-pine-default-a",
            "ui/paper-grove-trail",
        ])
    );
    for &(path, original) in FILES {
        assert_eq!(fs::read(root.join(path))?.as_slice(), original, "{path}");
    }
    let notices = fs::read_to_string(root.join("Asset Notices.txt"))?;
    assert!(notices.contains("Kenney Nature Kit 2.1 (pine and rocks), CC0 1.0"));
    assert!(notices.contains("Kenney New Platformer Pack 1.1 (walker and flag), CC0 1.0"));
    assert!(notices.contains("MIT License"));
    assert_eq!(
        fs::read_to_string(root.join("Font Notices.txt"))?,
        zeph_render::FONT_NOTICES
    );

    let mut browser = AssetBrowser::new(&root);
    wait_for_assets(&mut browser)?;
    for (source, id) in [
        ("source/grove-red-flag.png", "texture/grove-red-flag"),
        ("source/grove-rock.glb", "mesh/grove-rock"),
        ("source/grove-walker-idle.png", "texture/grove-walker-idle"),
        (
            "source/grove-walker-step-a.png",
            "texture/grove-walker-step-a",
        ),
        (
            "source/grove-walker-step-b.png",
            "texture/grove-walker-step-b",
        ),
        (
            "source/tree-pine-default-a.png",
            "texture/tree-pine-default-a",
        ),
        ("source/waystation/block.gltf", "mesh/waystation-block"),
    ] {
        assert_source_mapping(&browser, source, id, "current")?;
    }
    let flag = "source/grove-red-flag.png";
    fs::copy(root.join("source/grove-walker-idle.png"), root.join(flag))?;
    browser.refresh()?;
    wait_for_assets(&mut browser)?;
    assert_source_mapping(&browser, flag, "texture/grove-red-flag", "changed")
}

fn wait_for_assets(browser: &mut AssetBrowser) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(30);
    while browser.is_busy() && Instant::now() < deadline {
        browser.poll();
        std::thread::sleep(Duration::from_millis(5));
    }
    let snapshot = serde_json::to_value(browser.inspect(0, 40))?;
    assert!(!browser.is_busy(), "{snapshot:#}");
    assert!(
        snapshot["scan_generation"].as_u64().unwrap() > 0,
        "{snapshot:#}"
    );
    Ok(())
}

fn assert_source_mapping(
    browser: &AssetBrowser,
    source: &str,
    id: &str,
    state: &str,
) -> Result<()> {
    let plan = serde_json::to_value(browser.inspect_reimport(Path::new(source))?)?;
    let cooked = Path::new("assets").join(AssetId::parse(id)?.relative_path());
    let rows = plan.as_array().unwrap();
    assert_eq!(rows.len(), 1, "{source}: {plan}");
    assert_eq!(rows[0]["id"], id);
    assert_eq!(rows[0]["state"], state, "{source}: {plan}");
    assert_eq!(
        serde_json::from_value::<PathBuf>(rows[0]["path"].clone())?,
        cooked
    );
    assert_eq!(
        serde_json::from_value::<PathBuf>(rows[0]["primary_source"].clone())?,
        Path::new(source)
    );
    Ok(())
}

#[test]
fn paper_grove_failure_rolls_back_and_fresh_copies_are_independent() -> Result<()> {
    let parent = tempfile::tempdir()?;
    let first = parent.path().join("New/First Trail");
    let failed = create_project("First Trail", &first, Template::PaperGrove, |stage| {
        assert!(stage.join(PROJECT_MANIFEST).is_file());
        assert!(stage.join("source/grove-rock.glb").is_file());
        anyhow::bail!("Rejected staged trail")
    });
    assert_eq!(
        failed
            .err()
            .context("project creation must stop")?
            .to_string(),
        "Rejected staged trail"
    );
    assert_eq!(fs::read_dir(parent.path())?.count(), 0);

    let mut draft = NewProject::test_draft("First Trail", &first);
    draft.choose_paper_grove();
    let (mut document, mut game) = draft.create()?;
    assert!(draft.create().is_err());
    game.execute(EditCommand::RenameEntity {
        scene: "trail".into(),
        entity: "goal".into(),
        name: "My flag".into(),
    })?;
    document.save(&mut game)?;

    let second = parent.path().join("Second Trail");
    let mut other_draft = NewProject::test_draft("Second Trail", &second);
    other_draft.choose_paper_grove();
    other_draft.create()?;
    let (_, first_game) = Document::load(&first)?;
    let (_, second_game) = Document::load(&second)?;
    assert_ne!(
        first_game.project().project_id(),
        second_game.project().project_id()
    );
    for (project, name) in [
        (first_game.project(), "My flag"),
        (second_game.project(), "Red flag goal"),
    ] {
        let scene = &project.scenes[project.scene_index(None)?];
        let goal = scene
            .entities()
            .unwrap()
            .entities
            .iter()
            .find(|entity| entity.id == "goal")
            .unwrap();
        assert_eq!(goal.name, name);
    }
    play_twice(second_game.project())
}

fn play_twice(project: &Project) -> Result<()> {
    let mut renderer = SceneRenderer::new(project, project.scene_index(None)?)?;
    finish_trail(project, &mut renderer)?;
    let menu = renderer.menu_mut().unwrap();
    menu.allow_host_actions([AssetId::parse("scene/start/trail")?]);
    menu.command(Command::Pause)?;
    menu.layout([EXTENT.width as f32, EXTENT.height as f32], [0.0; 4])?;
    menu.command(Command::Navigate {
        direction: Direction::Down,
    })?;
    menu.command(Command::Activate)?;
    assert_eq!(
        menu.drain_host_actions(),
        [(Layer::Pause, AssetId::parse("scene/start/trail")?)]
    );
    let mut restarted = SceneRenderer::new(project, project.scene_index(None)?)?;
    restarted.continue_gameplay_from(&renderer);
    finish_trail(project, &mut restarted)
}

fn finish_trail(project: &Project, renderer: &mut SceneRenderer) -> Result<()> {
    assert_status(project, renderer, 0, START)?;
    assert!((renderer.character_snapshot().unwrap().feet[2] - 3.6).abs() < 1e-4);
    let mut input = Router::new(project.input_map())?;
    input.keyboard_button(Key::W, true, Default::default())?;
    for tick in 0..137 {
        assert!(apply_replay_frame(&input.next_tick(), renderer)?);
        advance_replay_tick(renderer, tick)?;
    }
    assert!(renderer.character_snapshot().unwrap().feet[2] < -3.4);
    assert_status(project, renderer, 137, FINISH)
}

fn assert_status(
    project: &Project,
    renderer: &mut SceneRenderer,
    tick: u32,
    message: &str,
) -> Result<()> {
    let time = Duration::from_nanos((u64::from(tick) * 1_000_000_000).div_ceil(FIXED_HZ.into()));
    renderer.frame_at_current_pose(project, EXTENT, time)?;
    assert_eq!(
        renderer.gameplay_values().unwrap()["finish_status"],
        GameplayValue::Text(message.into())
    );
    let ui = renderer.menu().unwrap().ui().document();
    let status = ui.nodes.iter().find(|node| node.id == 2).unwrap();
    assert_eq!(status.text, message);
    Ok(())
}
