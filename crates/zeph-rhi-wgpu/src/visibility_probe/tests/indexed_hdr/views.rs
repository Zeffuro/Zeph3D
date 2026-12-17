use zeph_rhi::{MaterialDecalFrame, MaterialDecalTiles, MaterialDecalUniform};

use super::*;

#[test]
#[ignore = "requires native wgpu with projected material decals"]
fn native_indexed_hdr_switches_lit_normals_and_material_decals() -> Result<()> {
    let _gpu = crate::NATIVE_GPU_TEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut target = WgpuOffscreen::new_with_options(
        SIZE,
        Options {
            gpu_timing: false,
            validation: true,
            anti_aliasing: AntiAliasing::Off,
        },
    )?;
    let draws = draws(|texture| target.upload_texture(texture))?;
    let mesh = mesh()?;
    let instances = ResidentVisibilityInstances::new(vec![VisibilityInstance {
        center_half_size: [0., 0., 0.25, 1.],
        color: [0., 1., 0., 1.],
    }])?;
    let mut uniforms = lighting();
    uniforms.sun[3] = 1.;
    uniforms.local_light_count = [0, 1, 0, 0];
    uniforms.local_shadows = Default::default();
    uniforms.bloom[1] = 0.;
    let view = VisibilityView::with_eye(uniforms.camera_matrix, uniforms.eye)?;
    let mut stamps = MaterialDecalUniform::zeroed();
    stamps.count_and_grid[0] = 1;
    stamps.rects[0] = [0, 0, 1, 1];
    let stamp = &mut stamps.projectors[0];
    stamp.local_from_world = glam::Mat4::from_scale(glam::vec3(2., 2., 1.)).to_cols_array_2d();
    stamp.direction = [0., 0., 1., 0.];
    stamp.weights = [1.; 4];
    stamp.color = [0, 1, 1, 1];
    stamp.emission = stamp.color;
    let tiles = MaterialDecalTiles::zeroed();
    for ao in [0., 1.] {
        uniforms.ao.settings[1] = ao;
        let frame = |mode, material_decals| {
            let mut uniforms = uniforms;
            uniforms.settings[2] = mode;
            Frame {
                draws: &draws,
                lighting: Some(LightingFrame {
                    environment: None,
                    radiance_3d: None,
                    material_decals,
                    vertices: &[],
                    uniforms,
                }),
                ..indexed_frame(view, &mesh, &instances)
            }
        };
        let lit = target.draw_rgba8(frame(0., None))?;
        let normals = target.draw_rgba8(frame(2., None))?;
        for x in [32, 65] {
            let [r, g, b, _] = pixel(&lit, x);
            assert!(g > r.max(b), "lit at {x}: {r} {g} {b}");
            let [r, g, b, _] = pixel(&normals, x);
            assert!(
                r.abs_diff(188) <= 1 && g == r && b == 255,
                "normal at {x}: {r} {g} {b}"
            );
        }
        let mut upload = |rgba| {
            target.upload_texture(TextureUpload {
                extent: Extent {
                    width: 1,
                    height: 1,
                },
                format: TextureFormat::Rgba8Srgb,
                mips: &[rgba],
            })
        };
        let red = upload(vec![255, 0, 0, 255])?;
        let blue = upload(vec![0, 0, 255, 255])?;
        let stamped = |color_atlas| {
            frame(
                0.,
                Some(MaterialDecalFrame {
                    color_atlas,
                    data_atlas: draws[0].textures().next().unwrap(),
                    projectors: &stamps,
                    tiles: &tiles,
                    grid_extent: SIZE,
                }),
            )
        };
        let first = target.draw_rgba8(stamped(red))?;
        let second = target.draw_rgba8(stamped(blue))?;
        for x in [32, 65] {
            let [r, g, b, _] = pixel(&first, x);
            assert!(r > g.max(b), "red decal at {x}: {r} {g} {b}");
            let [r, g, b, _] = pixel(&second, x);
            assert!(b > r.max(g), "blue decal at {x}: {r} {g} {b}");
        }
        for image in [&first, &second] {
            assert_eq!(pixel(image, 12), pixel(&lit, 12));
            assert_eq!(pixel(image, 90), [0, 0, 0, 255]);
        }
        target.unload_texture(blue)?;
        assert!(target.draw_rgba8(stamped(blue)).is_err());
        assert!(target.draw_rgba8(stamped(red))? == first);
        assert!(target.draw_rgba8(frame(0., None))? == lit);
        target.unload_texture(red)?;
    }
    Ok(())
}
