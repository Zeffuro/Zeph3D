use std::{
    fs,
    path::Path,
    time::{Duration, Instant},
};

use anyhow::Context;
use zeph_render::{
    PreparedTexture, Project, SceneRenderer, SceneTextureCache, TextureSource,
    editing::{EditCommand, EditSession, EntityPropertyEdit},
};
use zeph_rhi::{
    FrameOutput, IndexedFrameInputs, RasterAa, RasterStage, raster_plan_with_visibility,
};

use super::*;

const SIZE: Extent = Extent {
    width: 640,
    height: 400,
};
const SHADER: &str = "assets/shader/harbor-ink.wgsl";

#[test]
#[ignore = "requires native graphics adapters"]
fn native_project_shader_rejects_bad_source_and_recovers_in_place() -> Result<()> {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase");
    let id = zeph_asset::AssetId::parse("shader/harbor-ink")?;
    for backend in [Backend::Wgpu, Backend::Vulkan] {
        if matches!(backend, Backend::Vulkan) && !cfg!(any(windows, target_os = "linux")) {
            continue;
        }
        let directory = tempfile::tempdir()?;
        for path in [
            "harbor-ink.project.json",
            SHADER,
            "assets/mesh/waystation-block.zasset",
            "assets/texture/landing-stencil.zasset",
        ] {
            let destination = directory.path().join(path);
            fs::create_dir_all(destination.parent().context("fixture path")?)?;
            fs::copy(fixture.join(path), destination)?;
        }
        let mut session =
            EditSession::load_manifest(&directory.path().join("harbor-ink.project.json"))?;
        let mut target = Offscreen::open(
            backend,
            SIZE,
            Options {
                validation: matches!(backend, Backend::Wgpu)
                    || std::env::var_os("VK_LAYER_PATH").is_some(),
                gpu_timing: true,
                ..Default::default()
            },
            None,
        )?;
        let mut scene = SceneRenderer::new(session.project(), 0)?;
        let mut cache = SceneTextureCache::default();
        scene.prepare_textures(session.project(), &mut cache, |source| {
            let TextureSource::Cooked(_, texture) = source else {
                anyhow::bail!("expected the fixture's cooked Sprite texture");
            };
            let prepared = PreparedTexture::new(texture, false, |format| {
                target.supports_texture_format(format)
            })?;
            Ok(target.upload_textures(&[prepared.upload()])?[0])
        })?;
        let start = Instant::now();
        let before = capture(&mut scene, session.project(), &cache, &mut target, 2)?;
        let cold_wall = start.elapsed();
        let cold = target.renderer_prepare_time();
        let start = Instant::now();
        let warm_image = capture(&mut scene, session.project(), &cache, &mut target, 2)?;
        let warm_wall = start.elapsed();
        let warm = target.renderer_prepare_time();
        assert!(before == warm_image);

        let path = directory.path().join(SHADER);
        let source = fs::read_to_string(&path)?;
        let invalid = source.replace(
            "mix(shade * hatch, lit, band)",
            "undefined_ink(shade, lit, band)",
        );
        let error = session
            .save_project_shader(directory.path(), &id, &source, &invalid)
            .expect_err("invalid WGSL must fail before publication");
        let error = format!("{error:#}");
        assert!(
            error.contains("harbor-ink.wgsl:11:") && error.contains("undefined_ink"),
            "{error}"
        );
        assert_eq!(fs::read_to_string(&path)?, source);
        let retained = capture(&mut scene, session.project(), &cache, &mut target, 2)?;
        assert!(retained == before);

        let changed = source
            .replace("0.94, 0.61, 0.24", "0.12, 0.82, 0.68")
            .replace("* 23.0", "* 10.0");
        let start = Instant::now();
        let _compiled = zeph_rhi::project_surface::Program::compile(SHADER, &changed)?;
        let compile_time = start.elapsed();
        session.save_project_shader(directory.path(), &id, &source, &changed)?;
        let start = Instant::now();
        let after = capture(&mut scene, session.project(), &cache, &mut target, 2)?;
        let revised_wall = start.elapsed();
        let recompile = target.renderer_prepare_time();
        let mut changed_pixels = [0; 2];
        for (index, (a, b)) in before
            .as_chunks::<4>()
            .0
            .iter()
            .zip(after.as_chunks::<4>().0)
            .enumerate()
        {
            let x = index % SIZE.width as usize;
            changed_pixels[usize::from(x >= SIZE.width as usize / 2)] += usize::from(a != b);
        }
        assert!(
            changed_pixels.iter().all(|count| *count > 1_000),
            "{changed_pixels:?}"
        );

        session.execute(EditCommand::SetEntityProperty {
            scene: "ink-study".into(),
            entities: vec!["glazed-block".into(), "harbor-mark".into()],
            property: EntityPropertyEdit::ProjectShader { value: None },
        })?;
        let mut unassigned = SceneRenderer::new(session.project(), 0)?;
        let built_in = capture(&mut unassigned, session.project(), &cache, &mut target, 0)?;
        assert!(built_in != before && built_in != after);
        println!(
            "{} on {}: {changed_pixels:?} changed pixels (mesh, Sprite), two draws in one draw pass. WGSL+SPIR-V {compile_time:?}. First, warm and revised prepare: {cold:?}, {warm:?}, {recompile:?}. Full capture: {cold_wall:?}, {warm_wall:?}, {revised_wall:?}.",
            backend.name(),
            target.adapter_name(),
        );
    }
    Ok(())
}

fn capture(
    scene: &mut SceneRenderer,
    project: &Project,
    cache: &SceneTextureCache,
    target: &mut Offscreen,
    expected_shaders: usize,
) -> Result<Vec<u8>> {
    scene
        .frame_at_current_pose(project, SIZE, Duration::ZERO)?
        .with_textures(cache, None, |frame| {
            let plan = raster_plan_with_visibility(
                frame,
                FrameOutput::Readback,
                IndexedFrameInputs::default(),
                RasterAa::Off,
            );
            assert_eq!(
                plan.steps()
                    .filter(|(stage, _)| matches!(stage, RasterStage::Draw))
                    .count(),
                1
            );
            assert_eq!(frame.stream_draws().len(), 2);
            assert_eq!(frame.project_surfaces.len(), expected_shaders);
            target.draw_rgba8(frame)
        })
}
