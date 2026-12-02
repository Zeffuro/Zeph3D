use super::*;

#[test]
fn property_control_updates_ordinary_visual_fields_and_undoes_one_batch() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let root = directory.path();
    let manifest = root.join("project.json");
    let showcase =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase/assets");
    for (namespace, asset) in [
        ("texture", "checker"),
        ("texture", "signal-ring"),
        ("mesh", "beacon"),
        ("mesh", "waystation-block"),
    ] {
        let name = format!("{namespace}/{asset}.zasset");
        fs::create_dir_all(root.join("assets").join(namespace))?;
        fs::copy(showcase.join(&name), root.join("assets").join(name))?;
    }
    let sprite = |size, facing| json!({"type":"sprite","texture":"texture/checker","size":size,"facing":facing});
    let fixture = json!({
        "version":1,"title":"Project","default_scene":"workshop",
        "materials":{"mint":{"version":1,"base_color":[0.3,1.0,0.5],"metallic":0.0,"roughness":0.7}},
        "scenes":[{"id":"workshop","title":"Workshop","background":[0,0,0],
            "geometry":{"type":"entities","entities":[
                {"id":"left","name":"Left","visual":sprite([2,3], "fixed")},
                {"id":"right","name":"Right","visual":sprite([4,5], "face_camera")},
                {"id":"mesh","name":"Mesh","visual":{"type":"mesh","asset":"mesh/beacon","material":"mint"}}
            ]}
        }]
    });
    fs::write(&manifest, serde_json::to_vec(&fixture)?)?;
    let inspect =
        |entity| json!({"kind":"inspect_properties","target":{"scene":"workshop","entity":entity}});
    let edit = |entities: &[&str], component, fields| {
        json!({
            "scene":"workshop","entities":entities,"component":component,"fields":fields
        })
    };
    let apply = |revision, edits: Vec<Value>| {
        json!({"kind":"set_properties","patch":{
            "revision":revision,"edits":edits
        }})
    };
    let name = || edit(&["left"], "zeph/entity", json!({"name":"New Left"}));
    let visuals = |entities, fields| edit(entities, "zeph/visual", fields);
    let accepted = || {
        vec![
            name(),
            visuals(&["left", "right"], json!({"asset":"texture/signal-ring"})),
            visuals(&["mesh"], json!({"asset":"mesh/waystation-block"})),
        ]
    };
    let replies = request_all(
        &manifest,
        &[
            json!({"kind":"inspect_properties"}),
            apply(
                0,
                vec![name(), visuals(&["left", "mesh"], json!({"size":[1,2]}))],
            ),
            apply(
                0,
                vec![
                    name(),
                    visuals(&["right"], json!({"asset":"texture/absent"})),
                ],
            ),
            apply(0, vec![name(), visuals(&["left"], json!({"size":[0,2]}))]),
            apply(
                0,
                vec![
                    name(),
                    visuals(&["left"], json!({"definition":null,"facing":"fixed"})),
                ],
            ),
            inspect("left"),
            apply(0, accepted()),
            apply(0, accepted()),
            inspect("left"),
            inspect("right"),
            inspect("mesh"),
            json!({"kind":"invoke","action":"undo"}),
            inspect("left"),
            inspect("right"),
            inspect("mesh"),
            json!({"kind":"invoke","action":"redo"}),
            inspect("mesh"),
            apply(1, vec![visuals(&["mesh"], json!({"material":null}))]),
            inspect("mesh"),
        ],
    )?;
    let result = |index: usize| &replies[index]["result"];
    let schema = result(0)["types"].as_array().unwrap();
    for id in ["zeph/entity", "zeph/visual"] {
        assert!(schema.iter().any(|entry| entry["id"] == id));
    }
    for (index, error) in [
        (1, "size and facing"),
        (2, "texture/absent"),
        (3, "sprite size"),
        (4, "individual fields"),
        (7, "stale"),
    ] {
        let reply = &replies[index];
        assert!(
            reply["error"]
                .as_str()
                .is_some_and(|text| text.contains(error)),
            "{reply}"
        );
    }
    assert_eq!(*result(6), json!({"changed":true,"revision":1}));
    let fields = |index: usize| &result(index)["components"]["zeph/visual"]["fields"];
    let name =
        |index: usize| &result(index)["components"]["zeph/entity"]["fields"]["name"]["value"];
    for (index, entity_name, asset, size, mode, revision) in [
        (5, "Left", "texture/checker", [2, 3], "fixed", 0),
        (8, "New Left", "texture/signal-ring", [2, 3], "fixed", 1),
        (9, "Right", "texture/signal-ring", [4, 5], "face_camera", 1),
        (12, "Left", "texture/checker", [2, 3], "fixed", 0),
        (13, "Right", "texture/checker", [4, 5], "face_camera", 0),
    ] {
        assert_eq!(name(index), entity_name);
        assert_eq!(result(index)["revision"], revision);
        assert_eq!(fields(index)["asset"]["value"], asset);
        assert_eq!(fields(index)["size"]["value"], json!(size.map(f64::from)));
        assert_eq!(fields(index)["facing"]["value"], mode);
    }
    assert_eq!(fields(10)["material"]["value"], "mint");
    assert_eq!(fields(10)["asset"]["value"], "mesh/waystation-block");
    assert_eq!(fields(14)["material"]["value"], "mint");
    assert_eq!(fields(14)["asset"]["value"], "mesh/beacon");
    assert_eq!(fields(16)["material"]["value"], "mint");
    assert_eq!(fields(16)["asset"]["value"], "mesh/waystation-block");
    assert_eq!(*result(17), json!({"changed":true,"revision":2}));
    assert_eq!(fields(18)["material"]["value"], Value::Null);
    assert_eq!(fields(18)["asset"]["value"], "mesh/waystation-block");
    Ok(())
}
