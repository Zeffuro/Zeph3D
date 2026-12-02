use super::*;

const BASE: &str = "texture/base";
const WALK_A: &str = "texture/walk-a";
const WALK_B: &str = "texture/walk-b";
const PREFAB_FRAME: &str = "texture/prefab-frame";
const MANIFEST_JSON: &[u8] = br#"{
    "version":1,"title":"Sprite images","default_scene":"room",
    "scenes":[
        {"id":"room","title":"Room","background":[0,0,0],"projection":"orthographic",
         "geometry":{"type":"entities","entities":[{
             "id":"runner","name":"Runner","visual":{"type":"sprite","texture":"texture/base","size":[1,1]},
             "components":[
                 {"type":"zeph/sprite-animation","version":1,"fields":{"initial":"Walk","clips":[
                     {"name":"Stand","fps":1,"frames":[[0,0,1,1]]},
                     {"name":"Walk","fps":8,"frames":[{"texture":"texture/walk-a"},{"texture":"texture/walk-b"}]}
                 ]}}
             ]
         }]}},
        {"id":"studio","title":"Studio","background":[0,0,0],
         "geometry":{"type":"cube","spin_radians_per_second":0}}
    ],
    "prefabs":{"unplaced":{"version":1,"entities":[{
        "id":"art","name":"Art","visual":{"type":"sprite","texture":"texture/base","size":[1,1]},
        "components":[{"type":"zeph/sprite-animation","version":1,"fields":{"initial":"Idle","clips":[
            {"name":"Idle","fps":1,"frames":[{"texture":"texture/prefab-frame"}]}
        ]}}]
    }]}}
}"#;

#[test]
fn sprite_image_sequence_export_includes_frame_only_textures_and_excludes_sources() -> Result<()> {
    let fixture = Fixture::new()?;
    fs::write(fixture.project.join(MANIFEST), MANIFEST_JSON)?;
    let texture = Asset::decode(include_bytes!(
        "../../../../../projects/showcase/assets/texture/checker.zasset"
    ))?;
    let source = b"original sprite PNG";
    let dependencies = [Dependency {
        kind: DependencyKind::Source,
        id: AssetId::parse("source/walk-a")?,
        hash: zeph_asset::content_hash(source),
    }];
    let write = |id, deps: &[Dependency]| -> Result<()> {
        fixture.write_asset(
            id,
            &encode(
                &AssetId::parse(id)?,
                AssetKind::Texture,
                texture.schema_version,
                deps,
                texture.payload,
            )?,
        )
    };
    fs::create_dir(fixture.project.join("source"))?;
    fs::write(fixture.project.join("source/walk-a.png"), source)?;
    write(BASE, &[])?;
    write(WALK_A, &dependencies)?;
    write(WALK_B, &[])?;
    write("texture/unreferenced", &[])?;

    let error = fixture.pack().unwrap_err();
    assert!(format!("{error:#}").contains("cooked asset texture/prefab-frame is missing"));
    fixture.assert_absent()?;
    fixture.write_asset(PREFAB_FRAME, &mesh(PREFAB_FRAME, &[], 1.0)?)?;
    let error = fixture.pack().unwrap_err();
    assert!(format!("{error:#}").contains("asset texture/prefab-frame is not a texture"));
    fixture.assert_absent()?;
    write(PREFAB_FRAME, &[])?;

    fixture.pack()?;
    let relocated = fixture.root.path().join("relocated");
    fs::rename(&fixture.output, &relocated)?;
    fs::rename(&fixture.project, fixture.root.path().join("parked source"))?;
    assert!(!fixture.project.exists());
    assert!(!relocated.join("source").exists());
    assert_eq!(
        names(&relocated.join("assets/texture"))?,
        [
            "base.zasset",
            "prefab-frame.zasset",
            "walk-a.zasset",
            "walk-b.zasset"
        ]
    );
    let project = Project::load(&relocated)?;
    assert_eq!(project.scenes.len(), 2);
    let runner = &project.scenes[0].entities().unwrap().entities[0];
    let references: Vec<_> = runner
        .components
        .sprite_animation()
        .unwrap()
        .image_textures()
        .map(AssetId::as_str)
        .collect();
    assert_eq!(references, [WALK_A, WALK_B]);
    Ok(())
}
