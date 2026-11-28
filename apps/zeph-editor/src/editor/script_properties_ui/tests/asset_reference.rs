use std::time::{Duration, Instant};

use crate::editor::assets::DraggedAsset;

use super::*;

#[test]
fn script_asset_reference_picker_and_drop_validate_catalog_and_support_cleanup()
-> anyhow::Result<()> {
    let project = tempfile::tempdir()?;
    let root = project.path();
    fs::write(root.join("project.json"), MANIFEST)?;
    fs::create_dir_all(root.join("assets/script"))?;
    fs::create_dir_all(root.join("assets/props"))?;
    let script = concat!(
        "--@property {\"name\":\"shape\",\"type\":\"asset\",\"asset_kind\":\"mesh\",\"default\":null}\n",
        "return function() return {} end\n",
    );
    fs::write(root.join("assets/script/motion.luau"), script)?;
    let relocated = root.join("assets/props/Base feature.zasset");
    fs::write(
        &relocated,
        include_bytes!("../../../../../../projects/showcase/assets/mesh/beacon.zasset"),
    )?;
    let wrong_kind = AssetId::parse("mesh/counterfeit")?;
    fs::write(
        root.join("assets/props/counterfeit.zasset"),
        zeph_asset::encode(
            &wrong_kind,
            zeph_asset::AssetKind::Texture,
            1,
            &[],
            b"texture",
        )?,
    )?;
    let (document, session) = Document::load(root)?;
    let mut editor = Editor::from_session(session, root, None);
    editor.document = Some(document);
    let context = egui::Context::default();
    let source = AssetId::parse("script/motion")?;
    let key = override_key(&source, "shape");
    let mesh = AssetId::parse("mesh/beacon")?;
    let selected = serde_json::to_value(ScriptValue::Asset(Some(mesh.clone())))?;
    assert!(
        editor.assets.is_busy(),
        "expected initial asset scan to start"
    );
    settle_assets(&mut editor.assets);

    click(&context, &mut editor, "Search properties");
    draw(
        &context,
        &mut editor,
        vec![egui::Event::Text("shape".into())],
    );
    click(&context, &mut editor, "Unset");
    let output = draw(&context, &mut editor, Vec::new());
    assert!(position(&output, "mesh/counterfeit").is_none());
    click(&context, &mut editor, "Search meshes");
    let output = draw(
        &context,
        &mut editor,
        vec![egui::Event::Text("BEACON".into())],
    );
    assert!(position(&output, "mesh/beacon").is_some());
    click(&context, &mut editor, "mesh/beacon");
    assert_eq!(authored(&editor, &key), Some(selected.clone()));
    editor.apply_edit(EditCommand::Undo {})?;
    assert_eq!(authored(&editor, &key), None);

    let target = position(&draw(&context, &mut editor, vec![]), "Unset").expect("asset field");
    let start = egui::pos2(365.0, 820.0);
    let mut drop = |id: AssetId, kind, project_root| {
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        draw(
            &context,
            &mut editor,
            vec![egui::Event::PointerMoved(start), button(start, true)],
        );
        egui::DragAndDrop::set_payload(
            &context,
            DraggedAsset {
                id,
                kind,
                project_root,
            },
        );
        draw(
            &context,
            &mut editor,
            vec![egui::Event::PointerMoved(target)],
        );
        draw(&context, &mut editor, vec![button(target, false)]);
        authored(&editor, &key)
    };
    assert_eq!(drop(mesh.clone(), BrowserKind::Texture, root.into()), None);
    assert_eq!(
        drop(mesh.clone(), BrowserKind::Mesh, root.join("other")),
        None
    );
    assert_eq!(drop(wrong_kind, BrowserKind::Mesh, root.into()), None);
    assert_eq!(
        drop(mesh, BrowserKind::Mesh, root.into()),
        Some(selected.clone())
    );
    editor.apply_edit(EditCommand::Undo {})?;
    assert_eq!(authored(&editor, &key), None);
    editor.apply_edit(EditCommand::Redo {})?;

    fs::remove_file(relocated)?;
    editor.assets.refresh()?;
    settle_assets(&mut editor.assets);
    click(&context, &mut editor, "Missing (mesh/beacon)");
    click(&context, &mut editor, "Unset");
    assert_eq!(
        authored(&editor, &key),
        Some(serde_json::to_value(ScriptValue::Asset(None))?)
    );
    click(&context, &mut editor, "Reset");
    assert_eq!(authored(&editor, &key), None);
    editor.apply_edit(EditCommand::Undo {})?;
    editor.apply_edit(EditCommand::Undo {})?;
    assert_eq!(authored(&editor, &key), Some(selected.clone()));

    let (path, saved) = editor.assets.read_script(&source)?;
    editor.assets.save_script(
        &source,
        &path,
        &saved,
        &script.replace("\"mesh\"", "\"texture\""),
    )?;
    let output = draw(&context, &mut editor, Vec::new());
    assert!(position(&output, "Unused asset references").is_some());
    click(&context, &mut editor, "Clear");
    assert_eq!(authored(&editor, &key), None);
    editor.apply_edit(EditCommand::Undo {})?;
    assert_eq!(authored(&editor, &key), Some(selected));
    Ok(())
}

fn settle_assets(assets: &mut AssetBrowser) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while assets.is_busy() {
        assert!(Instant::now() < deadline, "asset scan failed to complete");
        assets.poll();
        std::thread::sleep(Duration::from_millis(5));
    }
}
