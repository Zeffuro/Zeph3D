use std::{path::Path, sync::Arc};

use zeph_asset::AssetId;
use zeph_render::{AnimationPlayback, EntityVisual};

use super::{super::AnimationAssets, *};

#[test]
fn skinned_visual_picker_and_playback_apply_to_the_selection() -> anyhow::Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    let mut session = EditSession::load(&root)?;
    let scene_id = "entity-workshop";
    let asset = AssetId::parse("anim/signal-arm")?;
    let catalog: Arc<[AssetId]> = vec![asset.clone()].into();
    let mut editor = EntityEditor::default();
    let scene = session.inspect_scene(scene_id)?.scene.entities().unwrap();
    editor.refresh(scene_id, Some(scene), Some("left-marker"));
    assert!(editor.select_entity(scene_id, scene, Some("right-marker"), true));

    let context = egui::Context::default();
    let mut draw = |session: &EditSession, events, mode| {
        let project = session.project();
        let scene = session
            .inspect_scene(scene_id)
            .unwrap()
            .scene
            .entities()
            .unwrap();
        let mut edit = None;
        let output = context.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(480.0, 1000.0),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                edit = editor.inspector(
                    ui,
                    scene_id,
                    scene,
                    InspectorAssets {
                        project: None,
                        project_root: None,
                        meshes: &Default::default(),
                        scripts: None,
                        plugins: None,
                        script_details: None,
                        materials: project.materials(),
                        extensions: None,
                        animation: Some(AnimationAssets {
                            catalog: &catalog,
                            project,
                            revision: session.revision(),
                        }),
                    },
                    mode,
                );
            },
        );
        (edit, output.shapes)
    };
    let position = |shapes: &[egui::epaint::ClippedShape], label: &str| {
        shapes
            .iter()
            .find_map(|shape| text_position(&shape.shape, label))
            .unwrap_or_else(|| panic!("missing Inspector text: {label}"))
    };
    let click = |pos| {
        let event = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        vec![egui::Event::PointerMoved(pos), event(true), event(false)]
    };
    let apply = |session: &mut EditSession, edit, expected| -> anyhow::Result<()> {
        let Some(InspectorEdit::Apply(command)) = edit else {
            panic!("expected a typed visual edit");
        };
        let EditCommand::SetEntityProperty {
            scene,
            entities,
            property: EntityPropertyEdit::Visual { value },
        } = &command
        else {
            panic!("expected SetEntityProperty Visual");
        };
        assert_eq!(scene, scene_id);
        assert_eq!(entities, &["left-marker", "right-marker"]);
        assert_eq!(
            value,
            &Some(EntityVisual::Skinned {
                asset: asset.clone(),
                playback: expected,
                markers: Vec::new(),
            })
        );
        session.execute(command)
    };

    let idle = InspectorMode::Idle;
    let (_, shapes) = draw(&session, vec![], idle);
    assert!(
        draw(&session, click(position(&shapes, "Cube")), idle)
            .0
            .is_none()
    );
    let (_, shapes) = draw(&session, vec![], idle);
    assert!(
        draw(&session, click(position(&shapes, "Animations")), idle)
            .0
            .is_none()
    );
    let (_, shapes) = draw(&session, vec![], idle);
    let assignment = draw(&session, click(position(&shapes, asset.as_str())), idle).0;
    let default = AnimationPlayback::default();
    apply(&mut session, assignment, default)?;

    let (_, shapes) = draw(&session, vec![], idle);
    assert!(
        draw(&session, click(position(&shapes, "Loop clips")), idle)
            .0
            .is_none()
    );
    let (_, shapes) = draw(&session, vec![], idle);
    assert!(
        draw(
            &session,
            click(position(&shapes, "Apply playback")),
            InspectorMode::ExternalPreview,
        )
        .0
        .is_none()
    );
    let (_, shapes) = draw(&session, vec![], idle);
    let playback = draw(&session, click(position(&shapes, "Apply playback")), idle).0;
    apply(
        &mut session,
        playback,
        AnimationPlayback {
            looping: false,
            ..default
        },
    )?;
    session.execute(EditCommand::Undo {})?;
    let scene = session.inspect_scene(scene_id)?.scene.entities().unwrap();
    for id in ["left-marker", "right-marker"] {
        let entity = scene
            .entities
            .iter()
            .find(|entity| entity.id == id)
            .unwrap();
        assert_eq!(
            entity.visual,
            Some(EntityVisual::Skinned {
                asset: asset.clone(),
                playback: default,
                markers: Vec::new(),
            })
        );
    }
    Ok(())
}
