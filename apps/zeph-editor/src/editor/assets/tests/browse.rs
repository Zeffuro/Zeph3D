use std::path::Path;

use anyhow::{Context, Result};
use eframe::egui;
use zeph_asset::{Asset, AssetId, embedded_texture_id, encode};

use super::{asset_fixture, inspect, put, settle};
use crate::editor::assets::{AssetBrowser, BrowserKind, browse::Area};

#[test]
fn asset_sources_filter_includes_png_and_both_jpeg_extensions() -> Result<()> {
    let (_guard, project) = asset_fixture()?;
    let expected = [
        "source/banner.jpg",
        "source/icon.PNG",
        "source/panorama.JPEG",
        "source/surface.ktx2",
    ];
    for path in expected.into_iter().chain(["source/sky.hdr"]) {
        put(project.path(), path, b"source fingerprint")?;
    }

    let mut browser = AssetBrowser::new(project.path());
    settle(&mut browser);
    browser.change_area(Area::Sources);
    browser.set_filter(String::new(), Some(BrowserKind::Texture))?;
    let actual: Vec<_> = browser
        .displayed()
        .iter()
        .map(|&row| browser.index.files[row].path.as_path())
        .collect();
    assert_eq!(actual, expected.map(Path::new));
    Ok(())
}

#[test]
fn reimport_workflow_opens_review_and_reveals_selected_source() -> Result<()> {
    let (_guard, project) = asset_fixture()?;
    let source = Path::new("source/beacon.gltf");
    put(project.path(), "source/beacon.gltf", b"source fingerprint")?;
    let mut browser = AssetBrowser::new(project.path());
    settle(&mut browser);

    browser.set_filter("mesh/previous-selection".into(), Some(BrowserKind::Mesh))?;
    browser.review_sources_from_workflow()?;
    assert_eq!(browser.area, Area::Sources);
    assert_eq!(browser.displayed().len(), 1);
    assert!(!browser.details_open);
    settle(&mut browser);
    assert!(browser.reimport_review.take().is_some());

    browser.select(Some(source.into()))?;
    browser.set_filter("unrelated".into(), None)?;
    browser.review_sources_from_workflow()?;
    let selected = browser.displayed_selection().context("source revealed")?;
    assert_eq!(browser.index.files[selected].path, source);
    assert!(browser.details_open);
    settle(&mut browser);
    assert!(browser.reimport_review.is_some());
    Ok(())
}

#[test]
fn generated_gltf_textures_stay_indexed_and_can_be_revealed() -> Result<()> {
    let (_guard, project) = asset_fixture()?;
    let root = project.path();
    let texture = Asset::decode(include_bytes!(
        "../../../../../../projects/showcase/assets/texture/checker.zasset"
    ))?;
    let generated = embedded_texture_id(texture.payload);
    let named = AssetId::parse("texture/gltf/trail-paint")?;
    for id in [&generated, &named] {
        let relative = format!("assets/{}.zasset", id.as_str());
        put(
            root,
            &relative,
            &encode(
                id,
                texture.kind,
                texture.schema_version,
                &[],
                texture.payload,
            )?,
        )?;
    }

    let mut browser = AssetBrowser::new(root);
    settle(&mut browser);
    assert_eq!(inspect(&browser)["total"], 2);
    assert_eq!(browser.generated_texture_count, 1);
    assert_eq!(browser.displayed().len(), 1);
    assert_eq!(
        browser.index.files[browser.displayed()[0]].id.as_ref(),
        Some(&named)
    );
    assert!(browser.textures().contains(&generated));

    browser.set_generated_textures(true);
    assert_eq!(browser.displayed().len(), 2);
    browser.set_generated_textures(false);
    browser.set_filter("trail-paint".into(), Some(BrowserKind::Texture))?;
    assert_eq!(browser.generated_texture_count, 0);
    let path = Path::new("assets").join(generated.relative_path());
    browser.reveal_row(
        browser
            .index
            .find(&path)
            .context("generated texture indexed")?,
    );
    assert_eq!(browser.generated_texture_count, 1);
    assert_eq!(browser.selected.as_deref(), Some(path.as_path()));
    assert!(browser.displayed_selection().is_some());
    Ok(())
}

#[test]
fn asset_browser_shows_project_assets_and_reveals_managed_sources() -> Result<()> {
    let (_guard, project) = asset_fixture()?;
    let root = project.path();
    put(
        root,
        "assets/mesh/beacon.zasset",
        include_bytes!("../../../../../../projects/showcase/assets/mesh/beacon.zasset"),
    )?;
    put(
        root,
        "source/beacon.gltf",
        include_bytes!("../../../../../../projects/showcase/source/beacon.gltf"),
    )?;
    put(
        root,
        "source/beacon.bin",
        include_bytes!("../../../../../../projects/showcase/source/beacon.bin"),
    )?;

    let mut browser = AssetBrowser::new(root);
    settle(&mut browser);
    let ctx = egui::Context::default();
    let run = |browser: &mut AssetBrowser, events| {
        ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(260.0, 460.0),
                )),
                events,
                ..Default::default()
            },
            |ui| browser.show(ui),
        )
    };
    let click = |browser: &mut AssetBrowser, label: &str| -> Result<()> {
        let frame = run(browser, vec![]);
        let position = painted_label(&frame, label).with_context(|| format!("Find {label:?}"))?;
        let button = |pressed| egui::Event::PointerButton {
            pos: position,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        run(browser, vec![egui::Event::PointerMoved(position)]);
        run(browser, vec![button(true)]);
        run(browser, vec![button(false)]);
        Ok(())
    };

    let frame = run(&mut browser, vec![]);
    assert!(painted_label(&frame, "beacon").is_some());
    assert!(painted_label(&frame, "beacon.gltf").is_none());
    assert!(painted_label(&frame, "beacon.bin").is_none());
    assert_eq!(inspect(&browser)["total"], 3);

    browser.set_filter("mesh/beacon".into(), Some(BrowserKind::Mesh))?;
    click(&mut browser, "beacon")?;
    click(&mut browser, "Show source")?;
    assert!(browser.area == Area::Sources);
    assert!(browser.query.is_empty() && browser.kind.is_none());
    assert_eq!(
        browser.selected.as_deref(),
        Some(Path::new("source/beacon.gltf"))
    );
    let frame = run(&mut browser, vec![]);
    assert!(painted_label(&frame, "beacon").is_none());
    assert!(painted_label(&frame, "beacon.gltf").is_some());
    assert!(painted_label(&frame, "beacon.bin").is_some());

    click(&mut browser, "Import source…")?;
    run(&mut browser, vec![]);
    let frame = run(&mut browser, vec![]);
    assert!(painted_label(&frame, "source/beacon.gltf").is_some());
    assert!(painted_label(&frame, "Cook new asset").is_some());
    assert_eq!(
        browser.selected.as_deref(),
        Some(Path::new("source/beacon.gltf"))
    );
    assert_eq!(inspect(&browser)["matched"], 3);
    Ok(())
}

pub(super) fn painted_label(frame: &egui::FullOutput, label: &str) -> Option<egui::Pos2> {
    frame.shapes.iter().find_map(|entry| match &entry.shape {
        egui::Shape::Text(text) if text.galley.text() == label => {
            let position = text.visual_bounding_rect().center();
            entry.clip_rect.contains(position).then_some(position)
        }
        _ => None,
    })
}
