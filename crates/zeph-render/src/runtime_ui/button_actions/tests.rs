use std::{fs, path::Path, time::Duration};

use serde_json::json;
use zeph_rhi::Extent;
use zeph_ui::{
    WidgetId,
    menu::{Command, PointerPhase},
};

use crate::{
    Project, SceneRenderer,
    editing::{EditCommand, EditSession},
};

use super::*;

#[test]
fn ui_action_list_validates_shared_targets_and_runs_mutations_in_order() -> Result<()> {
    let mut source = json!({
        "version":1,"title":"Action list","default_scene":"test",
        "scenes":[{"id":"test","title":"Test","background":[0,0,0],
            "geometry":{"type":"entities","gameplay_values":{"score":0},"entities":[]},
            "runtime_ui":{"document":"ui/test","font":"texture/canvas-font","script_widgets":{"drawer":2},
                "gameplay_actions":{
                    "gameplay/set":{"variable":"score","action":{"type":"set","value":2}},
                    "gameplay/multiply":{"variable":"score","action":{"type":"multiply_integer","factor":3}}
                }}
        }],
        "runtime_ui_overrides":{"ui/test":{"schema_version":3,"startup_layer":"pause","nodes":[
            {"id":1,"layer":"pause","text":"Open inventory","layout":{"size":[180,30]},
             "kind":{"type":"button","intent":{"action_list":{"actions":[
                "widget/show/drawer","widget/hide/drawer","widget/toggle-visibility/drawer",
                "gameplay/set","gameplay/multiply","ui-signal/opened"
             ]}}}},
            {"id":2,"layer":"pause","kind":{"type":"label"},"text":"Drawer","hidden":true,
                "layout":{"offset":[200,0],"size":[140,24]}}
        ]}}
    });
    let load = |source: &serde_json::Value| -> Result<Project> {
        Project::read_manifest(serde_json::to_vec(source)?.as_slice())
    };
    let project = load(&source)?;
    let mut scene = SceneRenderer::new(&project, 0)?;
    let menu = scene.menu_mut().unwrap();
    menu.layout([500.0, 300.0], [0.0; 4])?;
    assert!(menu.is_paused());
    assert!(!menu.ui().items().iter().any(|item| item.id == 2));
    menu.command(Command::Activate)?;
    assert!(scene.dispatch_gameplay_ui_actions()?);
    assert_eq!(scene.gameplay_integer("score"), Some(6));
    assert!(
        scene
            .menu()
            .unwrap()
            .ui()
            .items()
            .iter()
            .any(|item| item.id == 2)
    );

    let mut second = source["scenes"][0].clone();
    second["id"] = json!("second");
    second["runtime_ui"]
        .as_object_mut()
        .unwrap()
        .remove("script_widgets");
    source["scenes"].as_array_mut().unwrap().push(second);
    assert!(format!("{:#}", load(&source).err().unwrap()).contains("Script name"));
    source["scenes"].as_array_mut().unwrap().pop();
    source["runtime_ui_overrides"]["ui/test"]["nodes"][0]["kind"]["intent"]["action_list"]["actions"]
        [1] = json!("scene/quit");
    assert!(format!("{:#}", load(&source).err().unwrap()).contains("action list"));
    Ok(())
}

#[test]
fn paused_ui_button_actions_toggle_immediately_and_deliver_signals_once() -> Result<()> {
    let root = tempfile::tempdir()?;
    let project = root.path();
    let atlas = Path::new("assets/texture/canvas-font.zasset");
    fs::create_dir_all(project.join(atlas.parent().unwrap()))?;
    fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../projects/showcase")
            .join(atlas),
        project.join(atlas),
    )?;
    fs::create_dir_all(project.join("assets/script"))?;
    fs::write(
        project.join("assets/script/signal.luau"),
        r#"
return function(_, _, _, _, gameplay)
    local count = 0
    for _, event in ipairs(gameplay.ui_events) do
        assert(event.kind == "activated" and event.name == "confirm-deploy")
        count += 1
    end
    return {}, {values = {presses = gameplay.values.presses + count}}
end
"#,
    )?;
    let source = json!({
        "version":1,"title":"UI Signals","default_scene":"test",
        "scenes":[{"id":"test","title":"Test","background":[0,0,0],
            "geometry":{"type":"entities","gameplay_values":{"presses":0},"entities":[
                {"id":"logic","name":"Logic","components":[{"type":"zeph/luau-script","version":1,
                 "fields":{"source":"script/signal"}}]}
            ]},
            "runtime_ui":{"document":"ui/test","font":"texture/canvas-font","script_widgets":{"drawer":4}}
        }],
        "runtime_ui_overrides":{"ui/test":{"schema_version":2,"layers":[{"layer":"pause","focus":1}],"nodes":[
            {"id":1,"layer":"pause","text":"Toggle drawer","layout":{"size":[160,28],"offset":[24,20]},
             "kind":{"type":"button","intent":{"host_action":{"id":"widget/toggle-visibility/drawer"}}}},
            {"id":2,"layer":"pause","text":"Deploy","layout":{"size":[160,28],"offset":[24,60]},
             "kind":{"type":"button","intent":{"host_action":{"id":"ui-signal/confirm-deploy"}}}},
            {"id":3,"layer":"pause","text":"Resume","layout":{"size":[160,28],"offset":[24,100]},
             "kind":{"type":"button","intent":"resume"}},
            {"id":4,"layer":"pause","text":"Drawer open","layout":{"size":[160,28],"offset":[206,20]},
             "kind":{"type":"label"},"hidden":true}
        ]}}
    });
    let file = project.join("project.json");
    fs::write(&file, serde_json::to_vec(&source)?)?;
    let mut edit = EditSession::load(project)?;
    assert!(
        edit.execute(EditCommand::SetScriptWidget {
            scene: "test".into(),
            widget: 4,
            name: None
        })
        .is_err()
    );
    let project = Project::load(project)?;
    let mut scene = SceneRenderer::new(&project, 0)?;
    scene.frame_at_current_pose(
        &project,
        Extent {
            width: 500,
            height: 300,
        },
        Duration::ZERO,
    )?;
    let point = |scene: &SceneRenderer, widget: WidgetId| {
        scene
            .menu()?
            .ui()
            .items()
            .iter()
            .find(|item| item.id == widget)
            .map(|item| {
                std::array::from_fn(|axis| f32::midpoint(item.rect.min[axis], item.rect.max[axis]))
            })
    };
    let command = |scene: &mut SceneRenderer, command| -> Result<()> {
        scene.menu_mut().unwrap().command(command)?;
        scene.dispatch_gameplay_ui_actions()?;
        Ok(())
    };
    command(&mut scene, Command::Back)?;
    assert!(scene.menu().unwrap().is_paused());
    assert!(point(&scene, 4).is_none());
    command(&mut scene, Command::Activate)?;
    assert!(point(&scene, 4).is_some());
    let position = point(&scene, 2).unwrap();
    for phase in [
        PointerPhase::Down,
        PointerPhase::Cancel,
        PointerPhase::Up,
        PointerPhase::Down,
        PointerPhase::Up,
    ] {
        command(
            &mut scene,
            Command::Pointer {
                id: 1,
                phase,
                position,
            },
        )?;
    }
    command(&mut scene, Command::Activate)?;
    assert_eq!(scene.gameplay_integer("presses"), Some(0));
    command(&mut scene, Command::Back)?;
    assert!(!scene.menu().unwrap().is_paused());
    scene.advance_simulation(Duration::from_millis(17))?;
    assert_eq!(scene.gameplay_integer("presses"), Some(2));
    scene.advance_simulation(Duration::from_millis(34))?;
    assert_eq!(scene.gameplay_integer("presses"), Some(2));
    assert!(scene.entity_script_fault("logic").is_none());
    Ok(())
}
