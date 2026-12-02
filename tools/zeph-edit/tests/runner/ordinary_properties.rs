use serde_json::json;

use super::*;

#[test]
fn property_cli_sets_and_clears_an_ordinary_visual_definition() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let root = directory.path();
    fs::create_dir_all(root.join("assets/texture"))?;
    fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../projects/showcase/assets/texture/checker.zasset"),
        root.join("assets/texture/checker.zasset"),
    )?;
    fs::write(
        root.join("project.json"),
        serde_json::to_vec(&json!({
            "version":1,"title":"Project","default_scene":"main",
            "scenes":[{"id":"main","title":"Main","background":[0,0,0],
                "geometry":{"type":"entities","entities":[{"id":"card","name":"Card"}]}
            }]
        }))?,
    )?;
    let command = |args: &[&str]| -> Result<Value> {
        let output = editor(root).args(args).output()?;
        assert!(output.status.success(), "{output:?}");
        Ok(serde_json::from_slice(&output.stdout)?)
    };
    let inspect = |source| command(&["inspect-properties", source, "main", "card"]);
    let write = |source, output, visual_fields| -> Result<()> {
        fs::write(
            root.join("patch.json"),
            serde_json::to_vec(&json!({
                "revision":0,"edits":[
                    {"scene":"main","entities":["card"],"component":"zeph/entity","fields":{"name":"Sprite Card"}},
                    {"scene":"main","entities":["card"],"component":"zeph/visual","fields":visual_fields}
                ]
            }))?,
        )?;
        assert_eq!(
            command(&["set-properties", source, "patch.json", "--output", output])?,
            json!({"changed":true,"revision":1})
        );
        Ok(())
    };
    let visual_key = "zeph/visual";
    assert_eq!(
        inspect(".")?["components"][visual_key]["fields"]["definition"]["value"],
        Value::Null
    );
    let sprite = json!({"type":"sprite","texture":"texture/checker","size":[2.0,1.0],"facing":"face_camera_upright"});
    write(".", "sprite.json", json!({"definition":sprite}))?;
    let authored = inspect("sprite.json")?;
    assert_eq!(
        authored["components"]["zeph/entity"]["fields"]["name"]["value"],
        "Sprite Card"
    );
    assert_eq!(
        authored["components"][visual_key]["fields"]["definition"]["value"],
        sprite
    );
    write(
        "sprite.json",
        "resized.json",
        json!({"size":[1,4],"facing":null}),
    )?;
    let resized = inspect("resized.json")?;
    let fields = &resized["components"][visual_key]["fields"];
    assert_eq!(fields["facing"]["value"], "fixed");
    assert_eq!(fields["size"]["value"], json!([1.0, 4.0]));
    assert_eq!(fields["asset"]["value"], "texture/checker");
    write("resized.json", "cleared.json", json!({"definition":null}))?;
    let cleared = inspect("cleared.json")?;
    let fields = &cleared["components"][visual_key]["fields"];
    assert_eq!(fields["definition"]["value"], Value::Null);
    assert!(fields.get("asset").is_none());
    Ok(())
}
