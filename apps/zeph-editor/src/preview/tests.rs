use std::path::Path;

use super::*;
use zeph_render::editing::{EditCommand, EditSession, RecipeMode, RecipeRequest};
use zeph_render::settings::{SceneEffect, SettingsLayers, SettingsPatch};
use zeph_rhi_wgpu::WgpuOffscreen;
use zeph_ui::{Direction, menu::Command};

mod button_appearance;
mod indexed_lights;
#[cfg(feature = "luau")]
mod indexed_scripts;
mod village_drag;

struct OffscreenTarget {
    gpu: WgpuOffscreen,
    extent: Extent,
}

impl OffscreenTarget {
    fn new(extent: Extent) -> Result<Self> {
        Ok(Self {
            gpu: WgpuOffscreen::new(extent, false)?,
            extent,
        })
    }
}

impl PreviewTarget for OffscreenTarget {
    type Output = egui::ColorImage;

    fn extent(&self) -> Extent {
        self.extent
    }

    fn draw(&mut self, frame: Frame<'_>) -> Result<Self::Output> {
        let pixels = self.gpu.draw_rgba8(frame)?;
        Ok(egui::ColorImage::from_rgba_unmultiplied(
            [self.extent.width as usize, self.extent.height as usize],
            &pixels,
        ))
    }

    fn draw_temporal(
        &mut self,
        frame: Frame<'_>,
        input: TemporalInput<'_>,
        continuous: bool,
    ) -> Result<Option<(Self::Output, u8)>> {
        let (pixels, samples) =
            self.gpu
                .draw_with_temporal(frame, Some(input), continuous, true)?;
        Ok(pixels.zip(samples).map(|(pixels, samples)| {
            let size = [self.extent.width as usize, self.extent.height as usize];
            (
                egui::ColorImage::from_rgba_unmultiplied(size, &pixels),
                samples,
            )
        }))
    }

    fn supports_texture_format(&self, format: TextureFormat) -> bool {
        self.gpu.supports_texture_format(format)
    }

    fn upload_textures(&mut self, uploads: &[TextureUpload<'_>]) -> Result<Vec<TextureHandle>> {
        self.gpu.upload_textures(uploads)
    }

    fn unload_material_atlas(&mut self, texture: TextureHandle) -> Result<()> {
        self.gpu.unload_texture(texture)
    }
}

#[test]
#[ignore = "requires a native wgpu adapter"]
fn graphics_preview_is_local_to_the_editing_viewport() -> Result<()> {
    let mut session =
        EditSession::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase"))?;
    let defaults = SettingsPatch {
        ambient_occlusion: Some(SceneEffect::Off),
        fog: Some(SceneEffect::Off),
        bloom: Some(SceneEffect::Off),
        ..Default::default()
    };
    session.execute(EditCommand::SetProjectSettings { settings: defaults })?;
    let project = session.project();
    let manifest = session.manifest_json()?;
    let mut preview = ScenePreview::new(OffscreenTarget::new(SIZE)?);
    println!("Preview adapter {}", preview.target.gpu.adapter_name());
    for (scene, overrides) in [
        (
            "screen-space-ao",
            SettingsPatch {
                ambient_occlusion: Some(SceneEffect::Authored),
                ..Default::default()
            },
        ),
        (
            "distance-fog",
            SettingsPatch {
                fog: Some(SceneEffect::Authored),
                ..Default::default()
            },
        ),
        (
            "hdr-bloom",
            SettingsPatch {
                bloom: Some(SceneEffect::Authored),
                ..Default::default()
            },
        ),
    ] {
        let index = project.scene_index(Some(scene))?;
        preview.select(project, index)?;
        let baseline = preview.render(project, index)?.pixels;
        let layers = SettingsLayers {
            project: Some(project.default_settings()),
            ..Default::default()
        };
        let settings = SettingsLayers {
            preview: Some(&overrides),
            ..layers
        }
        .effective();
        preview.set_graphics_preview(settings);
        let edited = preview.render(project, index)?.pixels;
        let changed = edited.iter().zip(&baseline).filter(|(a, b)| a != b).count();
        assert!(changed > 0, "{scene} preview did not change any pixels");
        println!("{scene} changed {changed} pixels");
        preview.rebuild(project, index)?;
        preview.set_graphics_preview(settings);
        assert_eq!(
            preview.render(project, index)?.pixels,
            edited,
            "{scene} lost its override after rebuild"
        );
        let mut play = SceneRenderer::new(project, index)?;
        assert_eq!(
            preview.render_play(project, index, &mut play, 0)?.pixels,
            baseline,
            "{scene} leaked into Play"
        );
        preview.set_graphics_preview(layers.effective());
        assert_eq!(
            preview.render(project, index)?.pixels,
            baseline,
            "{scene} did not restore the project setting"
        );
    }
    assert_eq!(session.manifest_json()?, manifest);
    Ok(())
}

#[test]
#[ignore = "requires a native wgpu adapter"]
fn preview_steps_and_caches_textures_on_one_offscreen_device() -> Result<()> {
    let project =
        Project::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase"))?;
    let mut preview = ScenePreview::new(OffscreenTarget::new(SIZE)?);
    println!("Preview adapter {}", preview.target.gpu.adapter_name());
    let clear = project.scene_index(Some("clear"))?;
    preview.select(&project, clear)?;
    let initial = preview.render(&project, clear)?;
    for _ in 0..15 {
        preview.step()?;
        preview.render(&project, clear)?;
    }
    assert_ne!(
        preview.render(&project, clear)?.pixels[0],
        initial.pixels[0]
    );
    let cube = project.scene_index(Some("cube"))?;
    preview.select(&project, cube)?;
    let initial = preview.render(&project, cube)?;
    for _ in 0..14 {
        preview.step()?;
        preview.render(&project, cube)?;
    }
    preview.step()?;
    let advanced = preview.render(&project, cube)?;
    assert_ne!(advanced.pixels, initial.pixels);
    preview.rebuild(&project, cube)?;
    assert_eq!(preview.tick(), 15);
    assert_eq!(preview.render(&project, cube)?.pixels, advanced.pixels);

    let checker = project.scene_index(Some("checker"))?;
    preview.select(&project, checker)?;
    assert_eq!(preview.tick(), 0);
    let checker_image = preview.render(&project, checker)?;
    assert!(
        checker_image
            .pixels
            .iter()
            .any(|pixel| *pixel != checker_image.pixels[0])
    );
    assert_eq!(preview.textures.resident_count(), 1);
    let tiles = project.scene_index(Some("sprite-tiles"))?;
    preview.select(&project, tiles)?;
    assert_ne!(
        preview.render(&project, tiles)?.pixels,
        checker_image.pixels
    );
    assert_eq!(preview.textures.resident_count(), 1);
    let plugin = project.scene_index(Some("plugin-motion"))?;
    preview.select(&project, plugin)?;
    let initial = preview.render(&project, plugin)?;
    for _ in 0..12 {
        preview.step()?;
    }
    assert_ne!(preview.render(&project, plugin)?.pixels, initial.pixels);
    assert_eq!(preview.textures.resident_count(), 1);

    let indexed = project.scene_index(Some("indexed-textured-materials"))?;
    preview.select(&project, indexed)?;
    preview.render(&project, indexed)?;
    let resident = preview.textures.resident_count();
    assert!(resident > 2);
    preview.step()?;
    preview.render(&project, indexed)?;
    assert_eq!(preview.textures.resident_count(), resident);
    Ok(())
}

#[test]
#[ignore = "requires a native wgpu adapter"]
fn skinned_hdr_rebuild_restores_the_sampled_pose_after_the_lighting_edit() -> Result<()> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    let mut session = EditSession::load(&path)?;
    let id = "hdr-signal-arm";
    let index = session.project().scene_index(Some(id))?;
    let mut preview = ScenePreview::new(OffscreenTarget::new(SIZE)?);
    preview.select(session.project(), index)?;
    let initial = preview.render(session.project(), index)?;
    for _ in 0..48 {
        preview.step()?;
        preview.render(session.project(), index)?;
    }
    let advanced = preview.render(session.project(), index)?;
    assert_ne!(advanced.pixels, initial.pixels);
    session.execute(EditCommand::SetEntityHdr {
        scene: id.into(),
        hdr: None,
    })?;
    preview.rebuild(session.project(), index)?;
    assert_ne!(
        preview.render(session.project(), index)?.pixels,
        advanced.pixels
    );
    session.execute(EditCommand::Undo {})?;
    preview.rebuild(session.project(), index)?;
    assert_eq!(preview.tick(), 48);
    assert_eq!(
        preview.render(session.project(), index)?.pixels,
        advanced.pixels
    );
    Ok(())
}

#[test]
#[ignore = "requires a native wgpu adapter"]
fn recipe_preview_matches_applied_entities_on_the_gpu() -> Result<()> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    let mut session = EditSession::load(&path)?;
    let request = RecipeRequest {
        recipe: "signal-display".into(),
        scene: "prefab-workshop".into(),
        instance: "recipe-display".into(),
        parent: None,
        transform: zeph_render::EntityTransform {
            translation: [0.0, 0.0, -0.8],
            ..Default::default()
        },
        mode: RecipeMode::Linked,
        parameters: Default::default(),
    };
    let original = session.manifest_json()?;
    let plan = session.preview_recipe(&request)?;
    let project = session.project();
    let index = project.scene_index(Some(&request.scene))?;
    let mut preview = ScenePreview::new(OffscreenTarget::new(SIZE)?);
    println!("Preview adapter {}", preview.target.gpu.adapter_name());
    preview.select(project, index)?;
    let baseline = preview.render(project, index)?;
    preview.preview_entities(project, index, &plan.scene, false)?;
    let candidate = preview.render(project, index)?;
    assert_ne!(candidate.pixels, baseline.pixels);
    assert_eq!(session.manifest_json()?, original);
    preview.rebuild(project, index)?;
    assert_eq!(preview.render(project, index)?.pixels, baseline.pixels);
    session.execute(EditCommand::ApplyRecipe { request })?;
    preview.rebuild(session.project(), index)?;
    assert_eq!(
        preview.render(session.project(), index)?.pixels,
        candidate.pixels
    );
    Ok(())
}

#[test]
#[ignore = "requires a native wgpu adapter"]
fn authored_menu_matches_play_and_applies_safe_area_to_the_rendered_pixels() -> Result<()> {
    let project =
        Project::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase"))?;
    let index = project.scene_index(Some("runtime-ui"))?;
    let settings = PreviewSettings {
        width: 640,
        height: 960,
        insets: [72.0, 40.0, 16.0, 0.0],
        layer: Layer::Settings,
    };
    let mut preview = ScenePreview::new(OffscreenTarget::new(settings.extent())?);
    println!("Preview adapter {}", preview.target.gpu.adapter_name());
    preview.select(&project, index)?;
    let hud = preview.render(&project, index)?;

    preview.set_ui_preview(Some(settings), false, None)?;
    let authored = preview.render(&project, index)?;
    assert_ne!(authored.pixels, hud.pixels);

    let mut play = SceneRenderer::new(&project, index)?;
    let menu = play.menu_mut().context("missing workshop menu")?;
    menu.set_test_insets(settings.insets);
    menu.layout(settings.dimensions(), [0.0; 4])?;
    menu.command(Command::Pause)?;
    menu.command(Command::Navigate {
        direction: Direction::Down,
    })?;
    menu.command(Command::Activate)?;
    assert_eq!(menu.ui().layer(), Layer::Settings);
    assert_eq!(
        preview.render_play(&project, index, &mut play, 0)?.pixels,
        authored.pixels
    );

    preview.set_ui_preview(
        Some(PreviewSettings {
            insets: [0.0; 4],
            ..settings
        }),
        false,
        None,
    )?;
    assert_ne!(preview.render(&project, index)?.pixels, authored.pixels);
    preview.set_ui_preview(None, false, None)?;
    assert_eq!(preview.render(&project, index)?.pixels, hud.pixels);
    Ok(())
}
