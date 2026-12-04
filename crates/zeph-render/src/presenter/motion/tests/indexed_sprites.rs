use glam::{Mat4, Vec4};
use serde_json::json;
use zeph_scene::Runtime;

use super::*;

#[test]
fn indexed_sprite_motion_follows_the_camera_and_each_live_entity() -> Result<()> {
    let terrain = crate::TerrainSettings::default();
    let terrain_count = terrain.vertex_budget();
    let mut entities = vec![json!({
        "id":"card","name":"Card","transform":{"translation":[0,1.2,0]},
        "visual":{"type":"sprite","texture":"texture/checker","size":[2,2],"facing":"face_camera_upright"},
        "components":[{"type":"zeph/outline","version":1,"fields":{"enabled":true}}]
    })];
    let count = zeph_rhi::MAX_VERTICES / CUBE_VERTICES + 1;
    entities.extend((0..count).map(|index| {
        json!({"id":format!("cube-{index}"),"name":"Cube","visual":{"type":"cube"},
               "transform":{"translation":[20.0 + index as f32,0,0]}})
    }));
    let manifest = json!({
        "version":1,"title":"Cutout Motion","default_scene":"main",
        "scenes":[{"id":"main","title":"Main","background":[0,0,0],
            "geometry":{"type":"entities","terrain":terrain,"entities":entities}}]
    });
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    let project = Project::read_with_assets(&root, serde_json::to_vec(&manifest)?.as_slice())?;
    let mut renderer = SceneRenderer::authored(&project, 0)?;
    assert!(renderer.uses_indexed_entities());
    let card = authored_id(&renderer, "card");
    let mut camera = EditorCamera::for_scene(&project.scenes[0]);
    let mut history = MotionHistory::default();
    let (continuous, seed) = sample(
        &mut renderer,
        &project,
        &mut history,
        SIZE,
        0,
        Some(&camera),
    )?;
    assert!(!continuous);
    assert_eq!(seed.len(), terrain_count + 2 * QUAD_VERTICES);
    assert_seed(&seed);
    let card_span = history.pending.instances[&card].range.clone();
    assert_eq!(card_span, terrain_count..terrain_count + QUAD_VERTICES);
    let contour_span = card_span.end..seed.len();
    assert_eq!(history.pending.contours[&card].start, contour_span.start);
    assert_ne!(
        seed[card_span.start].current_clip,
        seed[contour_span.start].current_clip
    );
    history.commit();

    camera.orbit(0.35, 0.21)?;
    let (continuous, orbit) = sample(
        &mut renderer,
        &project,
        &mut history,
        SIZE,
        0,
        Some(&camera),
    )?;
    assert!(continuous);
    assert_previous(&orbit, &seed);
    assert_ne!(
        orbit[card_span.start].current_clip,
        seed[card_span.start].current_clip
    );
    assert_ne!(
        orbit[contour_span.start].current_clip,
        seed[contour_span.start].current_clip
    );
    history.commit();

    let style = renderer.surfaces.outline_for_entity(card).unwrap();
    let runtime = renderer.runtime.as_mut().unwrap();
    let visual = runtime.with_render_world(|world| {
        world
            .instances()
            .iter()
            .find(|instance| instance.entity == card)
            .unwrap()
            .visual
    });
    let copy = runtime.spawn(None, LocalTransform::default(), None, Some(visual))?;
    renderer.surfaces.bind_outline(copy, style, false);
    let (continuous, spawned) = sample(
        &mut renderer,
        &project,
        &mut history,
        SIZE,
        0,
        Some(&camera),
    )?;
    assert!(!continuous);
    let copy_span = history.pending.instances[&copy].range.clone();
    assert_seed(&spawned[copy_span.clone()]);
    assert_previous(
        &spawned[history.pending.instances[&card].range.clone()],
        &orbit[card_span],
    );
    let card_start = history.pending.contours[&card].start;
    let copy_start = history.pending.contours[&copy].start;
    let card_contour = card_start..card_start + QUAD_VERTICES;
    let copy_contour = copy_start..copy_start + QUAD_VERTICES;
    assert_previous(&spawned[card_contour.clone()], &orbit[contour_span]);
    assert_seed(&spawned[copy_contour.clone()]);
    history.commit();

    renderer
        .runtime
        .as_mut()
        .unwrap()
        .set_visual_offset(copy, Vec3::X)?;
    let (continuous, translated) = sample(
        &mut renderer,
        &project,
        &mut history,
        SIZE,
        0,
        Some(&camera),
    )?;
    assert!(continuous);
    assert_previous(&translated[copy_span.clone()], &spawned[copy_span.clone()]);
    assert_previous(
        &translated[copy_contour.clone()],
        &spawned[copy_contour.clone()],
    );
    assert_previous(
        &translated[card_contour.clone()],
        &spawned[card_contour.clone()],
    );
    assert_ne!(
        translated[copy_span.start].current_clip,
        spawned[copy_span.start].current_clip
    );
    assert_ne!(
        translated[copy_contour.start].current_clip,
        spawned[copy_contour.start].current_clip
    );
    history.commit();

    let edited = zeph_gameplay::OutlineStyle {
        color: [0.75, style.color[1], style.color[2]],
        ..style
    };
    let wider = zeph_gameplay::OutlineStyle {
        width: style.width + 2.0,
        ..edited
    };
    let pixelated = zeph_gameplay::OutlineStyle {
        pixelated: true,
        ..wider
    };
    for changed in [edited, wider, pixelated] {
        renderer.surfaces.bind_outline(copy, changed, false);
        let (continuous, restyled) = sample(
            &mut renderer,
            &project,
            &mut history,
            SIZE,
            0,
            Some(&camera),
        )?;
        assert!(!continuous);
        assert_previous(&restyled[copy_span.clone()], &translated[copy_span.clone()]);
        assert_previous(
            &restyled[card_contour.clone()],
            &translated[card_contour.clone()],
        );
        assert_seed(&restyled[copy_contour.clone()]);
        history.commit();
    }

    renderer.surfaces.bind_outline(
        copy,
        zeph_gameplay::OutlineStyle {
            enabled: false,
            ..pixelated
        },
        false,
    );
    let (continuous, disabled) = sample(
        &mut renderer,
        &project,
        &mut history,
        SIZE,
        0,
        Some(&camera),
    )?;
    assert!(!continuous);
    assert_eq!(disabled.len(), translated.len() - QUAD_VERTICES);
    assert!(!history.pending.contours.contains_key(&copy));
    history.commit();

    renderer.surfaces.bind_outline(copy, pixelated, false);
    let (continuous, restored) = sample(
        &mut renderer,
        &project,
        &mut history,
        SIZE,
        0,
        Some(&camera),
    )?;
    assert!(!continuous);
    assert_seed(&restored[copy_contour.clone()]);
    history.commit();
    let (continuous, stable) = sample(
        &mut renderer,
        &project,
        &mut history,
        SIZE,
        0,
        Some(&camera),
    )?;
    assert!(continuous);
    assert_previous(&stable, &restored);
    history.commit();

    let runtime = renderer.runtime.as_mut().unwrap();
    runtime.set_subtree_visible(card, false)?;
    runtime.set_subtree_visible(copy, false)?;
    let (continuous, empty) = sample(
        &mut renderer,
        &project,
        &mut history,
        SIZE,
        0,
        Some(&camera),
    )?;
    assert!(!continuous);
    assert_eq!(empty.len(), terrain_count);
    assert_previous(&empty, &translated[..terrain_count]);
    history.commit();
    assert!(
        sample(
            &mut renderer,
            &project,
            &mut history,
            SIZE,
            0,
            Some(&camera)
        )?
        .0
    );
    Ok(())
}

#[test]
fn indexed_sprite_motion_requires_same_order_identities_and_appearance() -> Result<()> {
    let mut runtime = Runtime::default();
    let first = runtime.spawn(None, Default::default(), None, None)?;
    let second = runtime.spawn(None, Default::default(), None, None)?;
    let replacement = runtime.spawn(None, Default::default(), None, None)?;
    let texture = AssetId::parse("texture/base")?;
    let alternate = AssetId::parse("texture/other")?;
    let view = materials::View {
        clip: Mat4::IDENTITY,
        eye: Vec3::Z,
        view_depth: Vec4::Z,
        level_back: Vec3::Z,
        style: ViewStyle::Standard,
        orthographic: true,
    };
    let quad = [Vertex {
        clip_position: [0.0, 0.0, 0.5, 1.0],
        color: [1.0; 4],
        uv: [0.2, 0.2],
        ..Default::default()
    }; QUAD_VERTICES];
    let mut other_uv = quad;
    other_uv[5].uv = [0.3, 0.2];
    let mut tint = quad;
    tint[5].color[1] = 0.5;
    let other_clip = quad.map(|vertex| Vertex {
        clip_position: [0.5, 0.0, 0.5, 1.0],
        ..vertex
    });
    let contour = quad.map(|vertex| Vertex {
        clip_position: [0.6, 0.0, 0.5, 1.0],
        normal_roughness: [3.0, 0.0, 0.0, zeph_rhi::SPRITE_OUTLINE],
        view_metallic: [0.25, 0.25, 0.75, 0.75],
        ..vertex
    });
    let mut history = MotionHistory::default();
    let record = |history: &mut MotionHistory,
                  entities: [EntityId; 2],
                  appearance: (&AssetId, bool),
                  vertices: &[Vertex; QUAD_VERTICES],
                  first_contour: [Vertex; QUAD_VERTICES]| {
        history.begin_attempt();
        history.begin_view(SIZE, view, 1, 1);
        history.record_indexed_sprite(entities[0], appearance, 0, vertices);
        history.record_indexed_sprite(entities[1], (&texture, true), QUAD_VERTICES, &other_clip);
        let stream = [*vertices, other_clip, first_contour, contour].concat();
        history.record_indexed_contour(entities[0], 2 * QUAD_VERTICES, &stream);
        history.record_indexed_contour(entities[1], 3 * QUAD_VERTICES, &stream);
    };
    record(
        &mut history,
        [first, second],
        (&texture, true),
        &quad,
        contour,
    );
    assert!(!history.indexed_sprites_match());
    assert!(!history.indexed_contours_match());
    history.ready = true;
    history.commit();

    for (entities, appearance, vertices, continuous, paired) in [
        ([first, second], (&texture, true), &quad, true, true),
        ([second, first], (&texture, true), &quad, false, true),
        ([replacement, second], (&texture, true), &quad, false, false),
        ([first, second], (&alternate, true), &quad, false, false),
        ([first, second], (&texture, false), &quad, false, false),
        ([first, second], (&texture, true), &other_uv, false, false),
        ([first, second], (&texture, true), &tint, false, false),
    ] {
        record(&mut history, entities, appearance, vertices, contour);
        assert_eq!(history.indexed_sprites_match(), continuous);
        assert_eq!(history.indexed_contours_match(), continuous);
        let current = &history.pending.vertices;
        let first_contour = 2 * QUAD_VERTICES..3 * QUAD_VERTICES;
        if paired {
            assert_previous(
                &current[..QUAD_VERTICES],
                &history.previous.vertices[history.previous.instances[&entities[0]].range.clone()],
            );
            let start = history.previous.contours[&entities[0]].start;
            assert_previous(
                &current[first_contour],
                &history.previous.vertices[start..start + QUAD_VERTICES],
            );
        } else {
            assert_seed(&current[..QUAD_VERTICES]);
            assert_seed(&current[first_contour]);
        }
        assert_previous(
            &current[QUAD_VERTICES..2 * QUAD_VERTICES],
            &history.previous.vertices[history.previous.instances[&entities[1]].range.clone()],
        );
        let start = history.previous.contours[&entities[1]].start;
        assert_previous(
            &current[3 * QUAD_VERTICES..],
            &history.previous.vertices[start..start + QUAD_VERTICES],
        );
    }

    let mut other_bounds = contour;
    for vertex in &mut other_bounds {
        vertex.view_metallic[2] += 0.125;
    }
    record(
        &mut history,
        [first, second],
        (&texture, true),
        &quad,
        other_bounds,
    );
    assert!(history.indexed_sprites_match());
    assert!(!history.indexed_contours_match());
    assert_seed(&history.pending.vertices[2 * QUAD_VERTICES..3 * QUAD_VERTICES]);
    Ok(())
}
