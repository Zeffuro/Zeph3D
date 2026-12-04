use bytemuck::Zeroable;
use zeph_rhi::{LightingUniforms, LightingVertex, Options};

use super::*;

#[test]
#[ignore = "requires a native Vulkan adapter"]
fn native_radiance_reuses_buffers_when_site_occupancy_shrinks() -> Result<()> {
    let gpu = Rc::new(Gpu::new_headless(Options {
        validation: cfg!(windows) || std::env::var_os("VK_LAYER_PATH").is_some(),
        ..Options::default()
    })?);
    let lighting = super::super::Lighting::new(gpu.clone(), AntiAliasing::Off)?;
    let mut cache = Radiance::new(&gpu)?;
    let make_plan = |left| -> Result<_> {
        let vertices =
            [[left, 0.0, 0.0], [left + 0.06, 0.0, 0.0], [left, 0.0, 0.06]].map(|position| {
                LightingVertex {
                    position,
                    normal: [0.0, 1.0, 0.0],
                    albedo_metallic: [1.0, 0.5, 0.0, 0.0],
                    roughness: 0.8,
                    emission: 1.0,
                }
            });
        let plan = Plan::from_flat_vertices(&vertices, 64)?.unwrap();
        Ok((vertices, Arc::new(plan)))
    };
    let (wide_vertices, wide) = make_plan(0.18)?;
    let (narrow_vertices, narrow) = make_plan(0.05)?;
    assert!(wide.buffer_size(Buffer::Tallies) > narrow.buffer_size(Buffer::Tallies));
    let input = |vertices, plan| LightingFrame {
        vertices,
        uniforms: LightingUniforms::zeroed(),
        environment: None,
        material_decals: None,
        radiance_3d: Some(plan),
    };
    cache.prepare(
        &gpu,
        &lighting.bindings,
        input(&wide_vertices, &wide),
        AntiAliasing::Off,
    )?;
    let ready = cache.workload.as_ref().unwrap();
    let handles: Vec<_> = ready.storage.iter().map(|buffer| buffer.handle).collect();
    let upload = ready.upload.handle();
    let pool = ready.pool;
    cache.prepare(
        &gpu,
        &lighting.bindings,
        input(&narrow_vertices, &narrow),
        AntiAliasing::Off,
    )?;
    let ready = cache.workload.as_ref().unwrap();
    assert_eq!(
        handles,
        ready
            .storage
            .iter()
            .map(|buffer| buffer.handle)
            .collect::<Vec<_>>()
    );
    assert_eq!(ready.upload.handle(), upload);
    assert_eq!(ready.pool, pool);
    assert!(Arc::ptr_eq(ready.plan.as_ref().unwrap(), &narrow));
    Ok(())
}
