use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use anyhow::Result;
use eframe::egui;
use serde_json::json;
use zeph_asset::AssetId;
use zeph_render::editing::{EditCommand, EditSession, RuntimeUiEdit};
use zeph_ui::{ImageFit, NineSlice};

use super::{WidgetPanel, primary};
use crate::editor::assets::{BrowserKind, DraggedAsset};

#[test]
fn runtime_ui_appearance_drops_textures_and_repairs_slice_margins() -> Result<()> {
    let scratch = tempfile::tempdir()?;
    let root = scratch.path().to_owned();
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    fs::create_dir_all(root.join("assets/texture"))?;
    for filename in [
        "checker.zasset",
        "alpha-grille.zasset",
        "shaped-ui-font.zasset",
    ] {
        let relative = Path::new("assets/texture").join(filename);
        fs::copy(source.join(&relative), root.join(relative))?;
    }
    let manifest = json!({
        "version": 1,
        "title": "Image drop",
        "default_scene": "main",
        "scenes": [{
            "id": "main",
            "title": "Main",
            "background": [0.0, 0.0, 0.0],
            "geometry": { "type": "entities", "entities": [] },
            "runtime_ui": {
                "document": "ui/drop",
                "font": "texture/shaped-ui-font",
                "shaped_font": true
            }
        }],
        "runtime_ui_overrides": {
            "ui/drop": {
                "schema_version": 1,
                "nodes": [{ "id": 1, "kind": { "type": "panel" } }]
            }
        }
    });
    fs::write(root.join("project.json"), serde_json::to_vec(&manifest)?)?;
    let mut panel = WidgetPanel::with_session(EditSession::load(&root)?, scratch, "main", 1)?;
    panel.inspector = true;
    let end = Instant::now() + Duration::from_secs(30);
    while panel.editor.assets.is_busy() {
        assert!(Instant::now() < end, "asset scan timed out");
        panel.editor.assets.poll();
        std::thread::sleep(Duration::from_millis(5));
    }
    let checker = AssetId::parse("texture/checker")?;
    let grille = AssetId::parse("texture/alpha-grille")?;
    assert!(panel.editor.assets.textures().contains(&checker));
    assert!(panel.editor.assets.textures().contains(&grille));
    for (kind, project) in [
        (BrowserKind::Mesh, root.clone()),
        (BrowserKind::Texture, root.join("another-project")),
    ] {
        drop_image(&mut panel, "Add image", &checker, kind, project);
        assert!(panel.saved().image.is_none());
        assert!(!panel.editor.session.can_undo());
    }
    drop_image(
        &mut panel,
        "Add image",
        &checker,
        BrowserKind::Texture,
        root.clone(),
    );
    assert_eq!(panel.saved().image.as_ref().unwrap().texture, checker);
    panel.undo()?;
    assert!(panel.saved().image.is_none());
    assert!(!panel.editor.session.can_undo());
    panel.editor.apply_edit(EditCommand::Redo {})?;

    let mut node = panel.saved().clone();
    node.image.as_mut().unwrap().fit = ImageFit::NineSlice(NineSlice {
        margins: [44, 44, 44, 44],
        draw_center: false,
    });
    panel.editor.apply_ui_panel_edit(
        AssetId::parse("ui/drop")?,
        RuntimeUiEdit::SetWidget { node },
    )?;
    assert!(
        panel
            .editor
            .session
            .project()
            .texture_dimensions(&grille)
            .is_none()
    );
    drop_image(
        &mut panel,
        checker.as_str(),
        &grille,
        BrowserKind::Texture,
        root,
    );
    let image = panel.saved().image.as_ref().unwrap();
    assert_eq!(image.texture, grille);
    assert_eq!(
        image.fit,
        ImageFit::NineSlice(NineSlice {
            margins: [7; 4],
            draw_center: false
        })
    );
    panel.undo()?;
    let image = panel.saved().image.as_ref().unwrap();
    assert_eq!(image.texture, checker);
    assert_eq!(
        image.fit,
        ImageFit::NineSlice(NineSlice {
            margins: [44; 4],
            draw_center: false
        })
    );
    panel.editor.apply_edit(EditCommand::Redo {})?;
    assert_eq!(panel.saved().image.as_ref().unwrap().texture, grille);
    Ok(())
}

fn drop_image(
    panel: &mut WidgetPanel,
    field: &str,
    id: &AssetId,
    kind: BrowserKind,
    project_root: PathBuf,
) {
    let target = panel.position(field);
    let start = egui::pos2(638.0, 898.0);
    panel.draw(vec![egui::Event::PointerMoved(start), primary(start, true)]);
    egui::DragAndDrop::set_payload(
        &panel.context,
        DraggedAsset {
            id: id.clone(),
            kind,
            project_root,
        },
    );
    panel.draw(vec![egui::Event::PointerMoved(target)]);
    panel.draw(vec![primary(target, false)]);
}
