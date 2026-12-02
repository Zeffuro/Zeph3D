use std::sync::atomic::Ordering;

use super::*;

#[test]
#[ignore = "requires native Vulkan and the validation layer on Windows"]
fn queued_offscreen_texture_upload_owns_one_candidate_until_polled_or_dropped() -> Result<()> {
    let extent = Extent {
        width: 4,
        height: 4,
    };
    let mut target = VulkanOffscreen::new_with_options(
        extent,
        Options {
            validation: cfg!(target_os = "windows"),
            ..Options::default()
        },
    )?;
    let format = TextureFormat::Rgba8Srgb;
    let red = [255, 0, 0, 255];
    let green = [0, 255, 0, 255];
    let old = upload_texel(&mut target, format, red)?;
    let upload = || OwnedTextureUpload {
        extent: Extent {
            width: 1,
            height: 1,
        },
        format,
        mips: vec![green.to_vec()],
    };
    let vertices = quad([-1.0, 1.0], 0.5, [1.0; 4]);
    let draw = |target: &mut VulkanOffscreen, texture| {
        target.draw_rgba8(Frame {
            clear: [0.0; 4],
            vertices: &vertices,
            material_details: &[],
            material_uvs: &[],
            draws: &[Draw {
                first_vertex: 0,
                vertex_count: 6,
                texture: Some(DrawTexture::Sprite(texture)),
                alpha: AlphaMode::Opaque,
            }],
            lighting: None,
            project_surfaces: &[],
            terrain: None,
            radiance_2d: None,
            visibility: None,
        })
    };

    assert!(target.poll_texture_upload()?.is_none());
    target.begin_texture_upload(upload())?;
    assert!(target.begin_texture_upload(upload()).is_err());
    assert!(target.upload_texture(upload().as_upload()).is_err());
    assert_eq!(&draw(&mut target, old)?[..4], &red);
    let replacement = target.poll_texture_upload()?.expect("upload before draw");
    assert!(target.poll_texture_upload()?.is_none());
    target.unload_texture(old)?;
    assert!(draw(&mut target, old).is_err());
    assert_eq!(&draw(&mut target, replacement)?[..4], &green);

    target.begin_texture_upload(upload())?;
    target.resources.bindings.retire_pending()?;
    target.resources.bindings.retire_pending()?;
    assert!(target.poll_texture_upload()?.is_none());
    assert_eq!(&draw(&mut target, replacement)?[..4], &green);

    target.begin_texture_upload(upload())?;
    let errors = target.gpu.validation_errors().clone();
    drop(target);
    assert_eq!(errors.load(Ordering::Relaxed), 0);
    Ok(())
}
