use std::{fs, path::Path};

use serde_json::{Value, json};
use zeph_asset::{
    AnimationClip, AssetId, AssetKind, JointKeyframe, JointTransform, Mesh, MeshMaterial,
    MeshPrimitive, MeshVertex, SkeletonJoint, SkinAsset, SkinVertex, encode,
};

use super::*;

fn manifest(scenes: Vec<Value>) -> Result<Vec<u8>> {
    Ok(serde_json::to_vec(&json!({
        "version": 1, "title": "Capsule fit", "default_scene": "main", "scenes": scenes
    }))?)
}

fn scene(id: &str, source: bool, entities: Value) -> Value {
    json!({
        "id": id, "title": id, "background": [0, 0, 0], "source_mesh_coordinates": source,
        "geometry": {"type": "entities", "entities": entities}
    })
}

fn vertex(position: [f32; 3]) -> MeshVertex {
    MeshVertex {
        position,
        normal: [0.0, 0.0, 1.0],
        uv: [0.0; 2],
        color: [1.0; 4],
    }
}

fn cook(root: &Path, id: &str, kind: AssetKind, schema: u16, payload: &[u8]) -> Result<()> {
    let id = AssetId::parse(id)?;
    let output = root.join("assets").join(id.relative_path());
    fs::create_dir_all(output.parent().unwrap())?;
    fs::write(output, encode(&id, kind, schema, &[], payload)?)?;
    Ok(())
}

fn cook_mesh(root: &Path, positions: &[[f32; 3]], indices: Vec<u32>) -> Result<()> {
    let mesh = Mesh::new(vec![MeshPrimitive {
        vertices: positions.iter().copied().map(vertex).collect(),
        indices,
        material: MeshMaterial::default(),
        sidedness: Default::default(),
        uv_sets: None,
    }])?;
    cook(
        root,
        "mesh/fit",
        AssetKind::Mesh,
        mesh.schema_version(),
        &mesh.encode_payload(),
    )
}

fn assert_fit(actual: (f32, f32), bottom: f32, height: f32) {
    assert!(
        (actual.0 - bottom).abs() < 0.000_1,
        "{actual:?} bottom {bottom}"
    );
    assert!(
        (actual.1 - height).abs() < 0.000_1,
        "{actual:?} height {height}"
    );
}

#[test]
fn character_capsule_fit_uses_nested_world_axes_offsets_and_relative_translation() -> Result<()> {
    let root = tempfile::tempdir()?;
    cook_mesh(
        root.path(),
        &[[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]],
        vec![0, 1, 2],
    )?;
    let source = manifest(vec![scene(
        "main",
        true,
        json!([
            {"id":"ancestor", "name":"Ancestor", "transform":{
                "translation":[123, 900000, 20], "rotation_degrees":[0, 0, 90], "scale":[2, 3, 1]}},
            {"id":"actor", "name":"Actor", "parent":"ancestor", "transform":{
                "translation":[1, 2, 0], "rotation_degrees":[0, 0, -90], "scale":[4, -2, 1]}},
            {"id":"group", "name":"Group", "parent":"actor", "transform":{
                "translation":[2, 0.00390625, 0], "rotation_degrees":[0, 0, 90], "scale":[0.5, 2, 1]},
                "components":[{"type":"zeph/visual-offset", "version":1, "fields":{"y":30}}]},
            {"id":"mesh", "name":"Mesh", "parent":"group", "transform":{
                "translation":[0.125, 4, 0], "scale":[-1, 1, 1]},
            "visual":{"type":"cube"},
            "components":[
                {"type":"zeph/shared-visual", "version":2, "fields":{"mesh_asset":"mesh/fit"}},
                {"type":"zeph/visual-offset", "version":1, "fields":{"x":-0.625, "y":6}}]}
        ]),
    )])?;
    let project = Project::read_with_assets(root.path(), source.as_slice())?;
    let scene = project.scenes[0].entities().unwrap();
    assert_eq!(scene.character_fit_visuals("actor")?[0].id, "mesh");
    assert_fit(
        project.character_visual_fit_in_branch("main", "actor", "mesh")?,
        -1.515625,
        2.0,
    );
    Ok(())
}

#[test]
fn character_capsule_fit_projects_dense_rotated_mesh_vertices_in_render_units() -> Result<()> {
    let root = tempfile::tempdir()?;
    cook_mesh(
        root.path(),
        &[
            [0., 0., 0.],
            [10., -10., 0.],
            [-10., 12., 0.],
            [10., 12., 0.],
        ],
        [0, 1, 2].repeat(30_000),
    )?;
    let source = manifest(vec![scene(
        "main",
        false,
        json!([
            {"id":"actor", "name":"Actor", "transform":{"rotation_degrees":[0, 0, 45]},
                "visual":{"type":"mesh", "asset":"mesh/fit"}}
        ]),
    )])?;
    let project = Project::read_with_assets(root.path(), source.as_slice())?;
    let fit = project.character_visual_fit_in_branch("main", "actor", "actor")?;
    let unit = 2.5 / (22.0 * 2.0f32.sqrt());
    assert_fit(fit, -unit, 2.0 * unit);
    let actor = &project.scenes[0].entities().unwrap().entities[0];
    let (_, legacy_height) = project.character_visual_fit("main", actor)?;
    assert!((legacy_height - 42.0 * unit).abs() < 0.000_1);
    Ok(())
}

#[test]
fn character_capsule_fit_samples_skinned_playback_and_machine_initial_pose() -> Result<()> {
    let root = tempfile::tempdir()?;
    let skin = SkinAsset::new_imported(
        vec![SkeletonJoint {
            parent: None,
            rest: JointTransform::default(),
        }],
        vec![
            AnimationClip {
                duration: 1.0,
                tracks: vec![Vec::new()],
            },
            AnimationClip {
                duration: 1.0,
                tracks: vec![vec![
                    JointKeyframe {
                        time: 0.0,
                        transform: JointTransform {
                            translation: [0.0, 2.0, 0.0],
                            scale: [1.0, 2.0, 1.0],
                            ..Default::default()
                        },
                    },
                    JointKeyframe {
                        time: 0.5,
                        transform: JointTransform {
                            translation: [0.0, 3.0, 0.0],
                            scale: [1.0, 3.0, 1.0],
                            ..Default::default()
                        },
                    },
                ]],
            },
        ],
        [[0., 0., 0.], [1., 0., 0.], [0., 2., 0.]]
            .map(|point| SkinVertex {
                vertex: vertex(point),
                joints: [0; 4],
                weights: [1., 0., 0., 0.],
            })
            .to_vec(),
        vec![0, 1, 2],
        MeshMaterial::default(),
        vec![Mat4::IDENTITY.to_cols_array_2d()],
        vec!["Rest".into(), "Raised".into()],
    )?;
    cook(
        root.path(),
        "anim/fit",
        AssetKind::Animation,
        skin.schema_version(),
        &skin.encode_payload(),
    )?;
    let entities = json!([
        {"id":"actor", "name":"Actor"},
        {"id":"group", "name":"Group", "parent":"actor", "transform":{
            "translation":[0, -0.25, 0], "scale":[1, 2, 1]}},
        {"id":"playback", "name":"Playback", "parent":"group", "transform":{
            "translation":[0, 0.5, 0], "scale":[1, -0.5, 1]},
            "visual":{"type":"skinned", "asset":"anim/fit", "playback":{"clip":1, "speed":2}},
            "components":[{"type":"zeph/visual-offset", "version":1, "fields":{"y":0.25}}]},
        {"id":"machine", "name":"Machine", "parent":"group", "transform":{
            "translation":[0, 0.5, 0], "scale":[1, -0.5, 1]},
            "visual":{"type":"skinned", "asset":"anim/fit"},
            "components":[{"type":"zeph/visual-offset", "version":1, "fields":{"y":0.25}},
                {"type":"zeph/animation-state-machine", "version":1, "fields":{
                    "initial":"Start", "states":[{"name":"Start", "clip":"Raised", "looping":true}]}}]}
    ]);
    let source = manifest(vec![scene("main", false, entities)])?;
    let project = Project::read_with_assets(root.path(), source.as_slice())?;
    for visual in ["playback", "machine"] {
        assert_fit(
            project.character_visual_fit_in_branch("main", "actor", visual)?,
            -5.5,
            4.0,
        );
    }
    let cursor = Duration::from_millis(250);
    assert_fit(
        project.character_visual_fit_in_branch_at("main", "actor", "playback", cursor)?,
        -8.5,
        6.0,
    );
    assert_fit(
        project.character_visual_fit_in_branch_at("main", "actor", "machine", cursor)?,
        -5.5,
        4.0,
    );
    Ok(())
}

#[test]
fn character_capsule_fit_lists_only_branch_geometry_with_shared_visuals() -> Result<()> {
    let source = manifest(vec![
        scene(
            "main",
            false,
            json!([
                {"id":"borrowed", "name":"Borrowed Cube", "parent":"group", "components":[
                    {"type":"zeph/shared-visual", "version":2, "fields":{"source_entity":"outside"}},
                    {"type":"zeph/visual-offset", "version":1, "fields":{"x":0.25}}]},
                {"id":"actor", "name":"Actor", "transform":{
                    "translation":[0, 42, 0], "rotation_degrees":[0, 0, 90], "scale":[2, 3, 4]},
                    "visual":{"type":"cube"},
                    "components":[{"type":"zeph/visual-offset", "version":1, "fields":{"x":-0.5, "y":2}}]},
                {"id":"group", "name":"Group", "parent":"actor"},
                {"id":"sprite", "name":"Sprite", "parent":"actor",
                    "visual":{"type":"sprite", "texture":"texture/facing", "size":[2, 2], "facing":"face_camera"}},
                {"id":"outside", "name":"Unrelated", "visual":{"type":"cube"}}
            ]),
        ),
        scene(
            "other",
            false,
            json!([
                {"id":"different-scene", "name":"Different scene", "visual":{"type":"cube"}}
            ]),
        ),
    ])?;
    let project = Project::read_manifest(source.as_slice())?;
    let scene = project.scenes[0].entities().unwrap();
    assert_eq!(
        scene
            .character_fit_visuals("actor")?
            .into_iter()
            .map(|entity| entity.id.as_str())
            .collect::<Vec<_>>(),
        ["actor", "borrowed"]
    );
    assert_fit(
        project.character_visual_fit_in_branch("main", "actor", "actor")?,
        -3.0,
        4.0,
    );
    assert_fit(
        project.character_visual_fit_in_branch("main", "actor", "borrowed")?,
        -1.5,
        4.0,
    );
    for (visual, message) in [
        ("outside", "outside the actor's branch"),
        ("different-scene", "unknown entity"),
        ("group", "no assigned visual"),
        ("sprite", "no capsule fit geometry"),
    ] {
        let error = project
            .character_visual_fit_in_branch("main", "actor", visual)
            .unwrap_err();
        assert!(format!("{error:#}").contains(message), "{error:#}");
    }
    assert!(scene.character_fit_visuals("missing-actor").is_err());
    Ok(())
}

#[test]
fn character_capsule_fit_rejects_tiny_and_non_finite_extents() -> Result<()> {
    let root = tempfile::tempdir()?;
    cook_mesh(
        root.path(),
        &[[0., 0., 0.], [1., 0., 0.], [0., f32::MAX, 0.]],
        vec![0, 1, 2],
    )?;
    let source = manifest(vec![scene(
        "main",
        true,
        json!([
            {"id":"tiny", "name":"Tiny", "transform":{"scale":[1, 0.01, 1]}, "visual":{"type":"cube"}},
            {"id":"overflow", "name":"Overflow", "transform":{"scale":[1, 2, 1]},
                "visual":{"type":"mesh", "asset":"mesh/fit"}}
        ]),
    )])?;
    let project = Project::read_with_assets(root.path(), source.as_slice())?;
    for (actor, message) in [
        ("tiny", "at least 0.1"),
        ("overflow", "non-finite vertical extent"),
    ] {
        let error = project
            .character_visual_fit_in_branch("main", actor, actor)
            .unwrap_err();
        assert!(format!("{error:#}").contains(message), "{error:#}");
    }
    Ok(())
}
