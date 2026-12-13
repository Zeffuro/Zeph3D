use std::collections::BTreeSet;

use crate::{AssetId, Project, Result, RuntimeUiMode};

const INLINE: &str = r#"{
    "version":1,"title":"Café \u96ea \ud83d\ude80 \"quoted\"","default_scene":"room",
    "game_variables":{"integer":7,"number":7.0,"fraction":3.125e-2,"negative_zero":-0.0},
    "default_runtime_ui":{"document":"ui/launch","font":"texture/ui-font","shaped_font":true},
    "scenes":[{"id":"room","title":"Room\nTwo","background":[-0.0,0.10000000000000001,2.5e-1],
        "geometry":{"type":"entities","entities":[{"id":"console","name":"Console",
            "components":[{"type":"future/console","version":3,
                "fields":{"large":18446744073709551615,"escaped":"C:\\Zone\t\u00e9"}}]}]}}]
}"#;

#[test]
fn manifest_bytes_preserve_inline_values_and_inherited_ui() -> Result<()> {
    let input = format!("\n{INLINE}\r\n\t ");
    let (reader, slice) = parse_both(input.as_bytes())?;
    for project in [&reader, &slice] {
        assert_eq!(project.title, "Café 雪 🚀 \"quoted\"");
        let variables = project.game_variables();
        assert_eq!(variables["integer"].integer(), Some(7));
        assert_eq!(variables["number"].number(), Some(7.0));
        assert_eq!(variables["fraction"].number(), Some(0.03125));
        assert_eq!(
            variables["negative_zero"].number().map(f64::to_bits),
            Some((-0.0_f64).to_bits())
        );

        let scene = &project.scenes[project.scene_index(None)?];
        assert_eq!(scene.title, "Room\nTwo");
        assert_eq!(
            scene.background.map(f32::to_bits),
            [-0.0_f32, 0.1, 0.25].map(f32::to_bits)
        );
        assert_eq!(scene.runtime_ui_mode(), RuntimeUiMode::Inherit);
        assert!(!scene.has_runtime_ui_override());
        assert_eq!(
            scene.runtime_ui_id().map(AssetId::as_str),
            Some("ui/launch")
        );
        assert_eq!(
            scene.texture_id().map(AssetId::as_str),
            Some("texture/ui-font")
        );
        assert!(scene.uses_shaped_ui_font());

        let entity = &scene.entities().unwrap().entities[0];
        let fields = entity.components.get("future/console").unwrap().fields();
        assert_eq!(fields["large"].as_u64(), Some(u64::MAX));
        assert_eq!(fields["escaped"].as_str(), Some("C:\\Zone\té"));
    }
    Ok(())
}

#[test]
fn manifest_bytes_match_showcase_prefab_graph_and_asset_indexes() -> Result<()> {
    let input = include_bytes!("../../../../projects/showcase/sentry-outpost.project.json");
    let (reader, slice) = parse_both(input)?;
    let reader_world = reader.scenes[reader.scene_index(None)?].entities().unwrap();
    let slice_world = slice.scenes[slice.scene_index(None)?].entities().unwrap();
    assert_eq!(reader_world, slice_world);

    let west_mover = |world: &crate::EntityScene| {
        let entity = world
            .entities
            .iter()
            .find(|entity| {
                world
                    .prefab_member(&entity.id)
                    .is_some_and(|member| member.anchor == "west" && member.source == "mover")
            })
            .expect("resolved West Sentry prefab mover");
        entity
            .components
            .effective_behavior_state_machine()
            .expect("resolved West Sentry behavior graph")
            .clone()
    };
    let reader_machine = west_mover(reader_world);
    assert_eq!(reader_machine, west_mover(slice_world));
    assert_eq!(reader_machine.state_variable.as_deref(), Some("west_state"));

    let reader_assets: BTreeSet<_> = reader.asset_ids().collect();
    let slice_assets: BTreeSet<_> = slice.asset_ids().collect();
    assert_eq!(reader_assets, slice_assets);
    for expected in [
        "mesh/waystation-block",
        "anim/gltf-signal-arm",
        "ui/sentry-survey",
    ] {
        assert!(
            slice_assets.iter().any(|id| id.as_str() == expected),
            "{expected}"
        );
    }
    assert_eq!(reader.manifest_mesh_ids, slice.manifest_mesh_ids);
    assert_eq!(reader.manifest_animation_ids, slice.manifest_animation_ids);
    assert!(!slice.manifest_mesh_ids.is_empty());
    assert!(!slice.manifest_animation_ids.is_empty());
    Ok(())
}

#[test]
fn manifest_bytes_match_reader_json_rejections() {
    let trailing = format!("{INLINE}\ntrue");
    let cases: &[(&str, &[u8], &str)] = &[
        ("trailing value", trailing.as_bytes(), "trailing characters"),
        (
            "invalid UTF-8",
            b"{\"version\":1,\"title\":\"\xff\",\"default_scene\":\"room\"}",
            "invalid unicode code point",
        ),
        (
            "unpaired surrogate",
            br#"{"version":1,"title":"\ud800","default_scene":"room"}"#,
            "unexpected end of hex escape",
        ),
        (
            "duplicate decoded key",
            br#"{"version":1,"title":"Title","default_scene":"room","game_variables":{"score":1,"s\u0063ore":2}}"#,
            "duplicate key \"score\"",
        ),
        (
            "overflowing number",
            br#"{"version":1,"title":"Title","default_scene":"room","game_variables":{"score":1e400}}"#,
            "number out of range",
        ),
    ];
    for &(label, input, reason) in cases {
        assert_rejected(label, input, &[reason]);
    }
}

#[test]
fn manifest_bytes_match_reader_semantic_rejections() {
    let invalid_background = INLINE.replace("2.5e-1]", "1.5]");
    assert_rejected(
        "invalid scene background",
        invalid_background.as_bytes(),
        &["scene \"room\"", "background colors must be in 0..=1"],
    );

    let nonfinite_background = INLINE.replace("2.5e-1]", "1e39]");
    assert_rejected(
        "nonfinite scene background",
        nonfinite_background.as_bytes(),
        &["scene \"room\"", "background colors must be in 0..=1"],
    );

    assert_rejected(
        "split project without its directory",
        br#"{"version":1,"title":"Title","default_scene":"room","scene_files":[{"id":"room","path":"scenes/room.json"}]}"#,
        &["scene_files require a project directory"],
    );
}

fn parse_both(input: &[u8]) -> Result<(Project, Project)> {
    let reader = Project::read_manifest(input)?;
    let slice = Project::read_manifest_bytes(input)?;
    assert_eq!(serde_json::to_vec(&reader)?, serde_json::to_vec(&slice)?);
    Ok((reader, slice))
}

fn assert_rejected(label: &str, input: &[u8], reasons: &[&str]) {
    for (parser, result) in [
        ("reader", Project::read_manifest(input)),
        ("slice", Project::read_manifest_bytes(input)),
    ] {
        let error = result.expect_err(label);
        let message = format!("{error:#}");
        for reason in reasons {
            assert!(message.contains(reason), "{parser}, {label}: {message}");
        }
    }
}
