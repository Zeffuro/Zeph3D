use std::{fs, path::Path};

use anyhow::Result;
use serde_json::json;
use zeph_asset::{AssetId, AssetKind, Mesh, MeshPrimitive, MeshVertex, encode};

use super::{request_all, write_fixture};

fn write_mesh(root: &Path, id: &str, triangles: usize) -> Result<()> {
    let mesh = Mesh::new(vec![MeshPrimitive {
        vertices: [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]
            .map(|position| MeshVertex {
                position,
                normal: [0.0, 0.0, 1.0],
                uv: [0.0; 2],
                color: [1.0; 4],
            })
            .to_vec(),
        indices: [0, 1, 2].repeat(triangles),
        material: Default::default(),
        sidedness: Default::default(),
        uv_sets: None,
    }])?;
    let id = AssetId::parse(id)?;
    let bytes = encode(
        &id,
        AssetKind::Mesh,
        Mesh::SCHEMA_VERSION,
        &[],
        &mesh.encode_payload(),
    )?;
    fs::write(root.join("assets").join(id.relative_path()), bytes)?;
    Ok(())
}

#[test]
fn newly_cooked_mesh_visual_validates_and_round_trips_as_one_edit() -> Result<()> {
    let root = tempfile::tempdir()?;
    let project = root.path();
    write_fixture(&project.join("project.json"))?;
    fs::create_dir_all(project.join("assets/mesh"))?;
    write_mesh(project, "mesh/new", 1)?;
    write_mesh(project, "mesh/large", 800)?;
    fs::copy(
        project.join("assets/mesh/new.zasset"),
        project.join("assets/mesh/wrong-id.zasset"),
    )?;
    let visual = |asset| json!({"type":"mesh","asset":asset});
    let set = |asset| {
        json!({"kind":"invoke","action":"set_entity_property","edit":{
            "command":"set_entity_property","scene":"workshop","entities":["root","child"],
            "property":{"field":"visual","value":visual(asset)}
        }})
    };
    let inspect = || json!({"kind":"inspect"});
    let invoke = |action| json!({"kind":"invoke","action":action});
    let replies = request_all(
        project,
        &[
            inspect(),
            set("mesh/missing"),
            set("mesh/wrong-id"),
            set("mesh/large"),
            inspect(),
            invoke("undo"),
            inspect(),
            set("mesh/new"),
            inspect(),
            set("mesh/new"),
            invoke("undo"),
            inspect(),
            invoke("redo"),
            inspect(),
            invoke("save"),
        ],
    )?;
    for (index, reply) in replies.iter().enumerate() {
        assert_eq!(
            reply.get("error").is_some(),
            (1..=2).contains(&index),
            "{reply}"
        );
    }
    for (index, detail) in [(1, "mesh/missing"), (2, "declares ID")] {
        assert!(
            replies[index].to_string().contains(detail),
            "{}",
            replies[index]
        );
    }
    let state = |index: usize| &replies[index]["result"];
    let geometry = |index| &state(index)["scene"]["geometry"];
    assert!(state(4)["scene"].get("hdr").is_none());
    assert_eq!(state(4)["revision"], 1);
    assert_eq!(state(4)["dirty"], true);
    assert_eq!(geometry(6), geometry(0));
    assert_eq!(state(6)["dirty"], false);
    for (index, asset) in [(4, "mesh/large"), (8, "mesh/new")] {
        let mut expected = geometry(0).clone();
        for entity in expected["entities"].as_array_mut().unwrap() {
            entity["visual"] = visual(asset);
        }
        assert_eq!(&expected, geometry(index));
    }
    assert_eq!(geometry(11), geometry(0));
    assert_eq!(state(11)["dirty"], false);
    assert_eq!(geometry(13), geometry(8));
    let reopened = request_all(project, &[inspect()])?;
    assert_eq!(reopened[0]["result"]["scene"]["geometry"], *geometry(8));
    Ok(())
}
