use std::{path::Path, sync::Arc};

use zeph_asset::AssetId;
use zeph_render::SpriteAnimationFrame;
use zeph_render::editing::{EditCommand, EditSession};

use super::*;
use crate::editor::entities::{AnimationAssets, EntityEditor, InspectorAssets, InspectorMode};

const SCENE: &str = "entity-workshop";
const ENTITY: &str = "left-marker";

#[test]
fn sprite_animation_and_animator_are_authored_through_visual_inspector() -> Result<()> {
    author_clip_and_machine(false)
}

#[test]
fn sprite_image_frames_can_be_ordered_and_bound_through_visual_inspector() -> Result<()> {
    author_clip_and_machine(true)
}

fn author_clip_and_machine(separate_images: bool) -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    let mut session = EditSession::load(&root)?;
    let texture = AssetId::parse("texture/checker")?;
    let alpha = AssetId::parse("texture/alpha-grille")?;
    let floor = AssetId::parse("texture/radiance-floor")?;
    let ring = AssetId::parse("texture/signal-ring")?;
    let catalog: Arc<[AssetId]> = Arc::from([alpha.clone(), floor.clone(), ring.clone()]);
    let size = session.project().texture_dimensions(&texture).unwrap();
    session.execute(EditCommand::SetEntityProperty {
        scene: SCENE.into(),
        entities: vec![ENTITY.into()],
        property: EntityPropertyEdit::Visual {
            value: Some(EntityVisual::Sprite {
                texture: texture.clone(),
                size: [3.0, 2.0],
                facing: Default::default(),
            }),
        },
    })?;
    let read_entity_scene = |session: &EditSession| {
        session
            .inspect_scene(SCENE)
            .unwrap()
            .scene
            .entities()
            .unwrap()
            .clone()
    };
    let mut editor = EntityEditor::default();
    editor.refresh(SCENE, Some(&read_entity_scene(&session)), Some(ENTITY));
    let context = egui::Context::default();
    context.all_styles_mut(|style| style.animation_time = 0.0);
    let mut draw = |session: &EditSession, events| {
        let scene = read_entity_scene(session);
        let project = session.project();
        let mut edit = None;
        let output = context.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(420.0, 1500.0),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                let (_, added) = editor.inspector_header(
                    ui,
                    SCENE,
                    &scene,
                    InspectorMode::Idle,
                    true,
                    Some(project),
                );
                edit = editor
                    .inspector(
                        ui,
                        SCENE,
                        &scene,
                        InspectorAssets {
                            project: Some(project),
                            project_root: None,
                            meshes: &Default::default(),
                            textures: separate_images.then_some(&catalog),
                            previews: None,
                            scripts: None,
                            plugins: None,
                            script_details: None,
                            materials: project.materials(),
                            animation: Some(AnimationAssets {
                                catalog: &Default::default(),
                                project,
                                revision: session.revision(),
                                playing: false,
                            }),
                            extensions: None,
                        },
                        InspectorMode::Idle,
                    )
                    .or_else(|| added.map(InspectorEdit::Apply));
            },
        );
        (edit, output)
    };
    fn click(
        draw: &mut impl FnMut(
            &EditSession,
            Vec<egui::Event>,
        ) -> (Option<InspectorEdit>, egui::FullOutput),
        session: &EditSession,
        control: &str,
    ) -> Option<InspectorEdit> {
        let (_, output) = draw(session, Vec::new());
        fn find(shape: &egui::Shape, control: &str) -> Option<egui::Pos2> {
            match shape {
                egui::Shape::Text(text) if text.galley.text() == control => {
                    Some(text.visual_bounding_rect().center())
                }
                egui::Shape::Vec(shapes) => {
                    shapes.iter().rev().find_map(|shape| find(shape, control))
                }
                _ => None,
            }
        }
        let pos = output
            .shapes
            .iter()
            .rev()
            .find_map(|entry| find(&entry.shape, control))
            .unwrap_or_else(|| panic!("missing Inspector control {control:?}"));
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        draw(
            session,
            vec![egui::Event::PointerMoved(pos), button(true), button(false)],
        )
        .0
    }
    assert!(click(&mut draw, &session, "Sprite Animation").is_none());
    assert!(click(&mut draw, &session, "Add sprite animation").is_none());
    assert!(click(&mut draw, &session, "Apply sprite animation").is_none());
    let frames = if separate_images {
        assert!(click(&mut draw, &session, "Separate images").is_none());
        assert!(click(&mut draw, &session, "Add image frame").is_none());
        assert!(click(&mut draw, &session, alpha.as_str()).is_none());
        assert!(click(&mut draw, &session, "Add image frame").is_none());
        assert!(click(&mut draw, &session, ring.as_str()).is_none());
        assert!(click(&mut draw, &session, "Earlier frame").is_none());
        vec![
            SpriteAnimationFrame::Image {
                texture: ring.clone(),
            },
            SpriteAnimationFrame::Image {
                texture: alpha.clone(),
            },
        ]
    } else {
        assert!(click(&mut draw, &session, "Add rectangle").is_none());
        let [w, h] = size.map(|axis| axis.min(128));
        vec![SpriteAnimationFrame::Atlas([0, 0, w, h])]
    };
    let Some(InspectorEdit::Apply(edit)) = click(&mut draw, &session, "Apply sprite animation")
    else {
        panic!("expected a sprite animation edit");
    };
    session.execute(edit)?;
    let scene = read_entity_scene(&session);
    let entity = scene
        .entities
        .iter()
        .find(|entity| entity.id == ENTITY)
        .unwrap();
    let animation = entity.components.sprite_animation().unwrap();
    assert_eq!(animation.initial, "Clip 1");
    assert_eq!(animation.clips[0].frames, frames);
    assert_eq!(
        entity.visual,
        Some(EntityVisual::Sprite {
            texture,
            size: [3.0, 2.0],
            facing: Default::default(),
        })
    );

    assert!(click(&mut draw, &session, "Animation State Machine").is_none());
    let Some(InspectorEdit::Apply(edit)) =
        click(&mut draw, &session, "Add Animation State Machine")
    else {
        panic!("expected a state machine edit");
    };
    session.execute(edit)?;
    let scene = read_entity_scene(&session);
    let entity = scene
        .entities
        .iter()
        .find(|entity| entity.id == ENTITY)
        .unwrap();
    let graph = entity.components.animation_state_machine().unwrap();
    assert_eq!(graph.states[0].clip, animation.initial);
    assert!(graph.states[0].looping);

    session.execute(EditCommand::Undo {})?;
    session.execute(EditCommand::Undo {})?;
    assert!(
        read_entity_scene(&session)
            .entities
            .iter()
            .find(|entity| entity.id == ENTITY)
            .unwrap()
            .components
            .sprite_animation()
            .is_none()
    );
    session.execute(EditCommand::Redo {})?;
    session.execute(EditCommand::Redo {})?;
    let scene = read_entity_scene(&session);
    let entity = scene
        .entities
        .iter()
        .find(|entity| entity.id == ENTITY)
        .unwrap();
    assert_eq!(entity.components.sprite_animation(), Some(animation));
    assert_eq!(entity.components.animation_state_machine(), Some(graph));
    session.execute(EditCommand::Undo {})?;
    let history = session.undo_history().len();
    let before = session.manifest_json()?;
    assert!(click(&mut draw, &session, "Add Component").is_none());
    draw(&session, Vec::new());
    draw(
        &session,
        vec![egui::Event::Text("animation state machine".into())],
    );
    let (edit, _) = draw(
        &session,
        vec![egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }],
    );
    let Some(InspectorEdit::Apply(edit)) = edit else {
        panic!("expected Add Component to use the Sprite's starting clip");
    };
    session.execute(edit)?;
    assert_eq!(session.undo_history().len(), history + 1);
    let updated = read_entity_scene(&session);
    let entity = updated
        .entities
        .iter()
        .find(|entity| entity.id == ENTITY)
        .unwrap();
    assert_eq!(entity.components.animation_state_machine(), Some(graph));
    session.execute(EditCommand::Undo {})?;
    assert_eq!(session.undo_history().len(), history);
    assert_eq!(session.manifest_json()?, before);

    if separate_images {
        assert!(click(&mut draw, &session, "Frame 1 of 2").is_none());
        assert!(click(&mut draw, &session, &format!("2  {alpha}")).is_none());
        assert!(click(&mut draw, &session, alpha.as_str()).is_none());
        assert!(click(&mut draw, &session, alpha.as_str()).is_none());
        assert!(click(&mut draw, &session, "Apply sprite animation").is_none());

        assert!(click(&mut draw, &session, alpha.as_str()).is_none());
        assert!(click(&mut draw, &session, floor.as_str()).is_none());
        assert_eq!(session.manifest_json()?, before);
        let Some(InspectorEdit::Apply(edit)) = click(&mut draw, &session, "Apply sprite animation")
        else {
            panic!("expected a selected frame texture edit");
        };
        session.execute(edit)?;
        assert_eq!(session.undo_history().len(), history + 1);

        let mut replacement = animation.clone();
        replacement.clips[0].frames[1] = SpriteAnimationFrame::Image { texture: floor };
        let assert_animation = |session: &EditSession, expected: &SpriteAnimation| {
            let scene = read_entity_scene(session);
            let updated = scene
                .entities
                .iter()
                .find(|entity| entity.id == ENTITY)
                .unwrap();
            assert_eq!(updated.components.sprite_animation(), Some(expected));
            assert_eq!(updated.visual, entity.visual);
        };
        assert_animation(&session, &replacement);
        session.execute(EditCommand::Undo {})?;
        assert_eq!(session.undo_history().len(), history);
        assert_animation(&session, animation);
        session.execute(EditCommand::Redo {})?;
        assert_eq!(session.undo_history().len(), history + 1);
        assert_animation(&session, &replacement);
    }
    Ok(())
}
