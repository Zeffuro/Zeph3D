use super::*;
use zeph_render::PrefabDefinition;

#[test]
fn script_prefab_reference_picker_saves_library_key_and_supports_undo() -> anyhow::Result<()> {
    let project = tempfile::tempdir()?;
    let root = project.path();
    fs::write(root.join("project.json"), MANIFEST)?;
    fs::create_dir_all(root.join("assets/script"))?;
    fs::write(
        root.join("assets/script/motion.luau"),
        "--@property {\"name\":\"pickup\",\"type\":\"prefab\",\"default\":null}\nreturn function() return {} end\n",
    )?;
    let (document, session) = Document::load(root)?;
    let mut editor = Editor::from_session(session, root, None);
    editor.document = Some(document);
    let definition: PrefabDefinition = serde_json::from_value(serde_json::json!({
        "version":1,"entities":[{"id":"shape","name":"Shape"}]
    }))?;
    editor.apply_edit(EditCommand::DefinePrefab {
        prefab: "health-pickup".into(),
        definition,
    })?;
    let context = egui::Context::default();
    click(&context, &mut editor, "Search properties");
    draw(
        &context,
        &mut editor,
        vec![egui::Event::Text("pickup".into())],
    );
    click(&context, &mut editor, "Unset");
    click(&context, &mut editor, "health-pickup");
    let key = override_key(&AssetId::parse("script/motion")?, "pickup");
    let assigned = Some(serde_json::json!({"type":"prefab","value":"health-pickup"}));
    assert_eq!(authored(&editor, &key), assigned);
    editor.apply_edit(EditCommand::Undo {})?;
    assert_eq!(authored(&editor, &key), None);
    editor.apply_edit(EditCommand::Redo {})?;
    assert_eq!(authored(&editor, &key), assigned);
    click(&context, &mut editor, "Reset");
    assert_eq!(authored(&editor, &key), None);
    Ok(())
}
