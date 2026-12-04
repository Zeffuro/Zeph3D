use bytemuck::Zeroable;

use super::{
    Buffer, MAX_TRANSPORT_TEXTURE_DIMENSION, MAX_TRANSPORT_TEXTURES, MAX_TRANSPORT_TRIANGLES,
    MaterialTriangle, Plan, Stage, TextureSample, TransportTexture,
};
use crate::{
    AlphaMode, Frame, LightingFrame, LightingUniforms, LightingVertex, TextureAddressMode,
    TextureFilter, TextureSampler, radiance_geometry::flat_triangle,
};

fn frame(vertices: &[LightingVertex]) -> Frame<'_> {
    let mut uniforms = LightingUniforms::zeroed();
    uniforms.sun[2] = 1.0;
    uniforms.camera_matrix = std::array::from_fn(|i| std::array::from_fn(|j| f32::from(i == j)));
    Frame {
        clear: [0.0, 0.0, 0.0, 1.0],
        vertices: &[],
        material_details: &[],
        material_uvs: &[],
        draws: &[],
        lighting: Some(LightingFrame {
            radiance_3d: None,
            material_decals: None,
            vertices,
            uniforms,
            environment: None,
        }),
        visibility: None,
        project_surfaces: &[],
        terrain: None,
        radiance_2d: None,
    }
}

fn triangle(height: f32, emission: f32) -> [LightingVertex; 3] {
    [[0.0, height, 0.0], [0.6, height, 0.0], [0.0, height, 0.6]].map(|position| LightingVertex {
        position,
        normal: [0.0, 1.0, 0.0],
        albedo_metallic: [1.0, 0.5, 0.0, 0.0],
        roughness: 0.8,
        emission,
    })
}

fn material(vertices: &[LightingVertex; 3]) -> MaterialTriangle {
    MaterialTriangle {
        triangle: flat_triangle(vertices),
        emissive_uvs: [[0.0; 2]; 3],
        alpha_cutoff: 0.5,
        mask: None,
        emissive: None,
    }
}

#[test]
fn streamed_receivers_keep_draw_order_and_their_facing_hemispheres() -> anyhow::Result<()> {
    let front = material(&triangle(0.0, 0.0));
    let mut blend = material(&triangle(1.0, 5.0));
    blend.triangle.alpha = AlphaMode::Blend;
    let mut emitter = material(&triangle(2.0, 1.0));
    emitter.triangle.double_sided = false;
    let materials = [front, blend, emitter];
    let plan = Plan::from_streamed_material_triangles(&[], &materials, &[], 12, &[0, 3, 9], 64)?
        .expect("material-only receivers should prepare radiance");
    let gap = u32::MAX;
    assert_eq!(plan.flat_vertex_count(), 0);
    assert_eq!(plan.material_vertex_offset(), 0);
    assert_eq!(plan.material_vertex_count(), 12);
    assert_eq!(plan.receiver_map()[..6], [0, 1, 2, 3, 4, 5]);
    assert_eq!(plan.receiver_map()[6..18], [gap; 12]);
    assert_eq!(plan.receiver_map()[18..], [6, gap, 7, gap, 8, gap]);
    let donor_normal = |id: usize| &plan.scene_words()[24 + 12 * id + 3..24 + 12 * id + 6];
    assert_eq!(donor_normal(0), &[0, 1.0_f32.to_bits(), 0]);
    assert_eq!(donor_normal(1), &[0, (-1.0_f32).to_bits(), 0]);
    for starts in [&[0, 3][..], &[0, 0, 9], &[0, 3, 10], &[0, 3, 12]] {
        assert!(
            Plan::from_streamed_material_triangles(&[], &materials, &[], 12, starts, 64).is_err()
        );
    }
    Ok(())
}

fn geometry(plan: &Plan) -> &[u32] {
    let words = plan.scene_words();
    &words[words[22] as usize..]
}

#[test]
fn sparse_radiance_keeps_camera_changes_out_of_prepared_inputs() -> anyhow::Result<()> {
    let vertices = [triangle(0.0, 0.0), triangle(1.0, 2.0)].concat();
    let source = frame(&vertices);
    let mut camera = source;
    camera.lighting.as_mut().unwrap().uniforms.camera_matrix[3][0] = 0.25;
    let plan = Plan::from_frame(source, 64)?.unwrap();
    let moved = Plan::from_frame(camera, 64)?.unwrap();
    assert_eq!(plan.scene_words(), moved.scene_words());
    assert_eq!(plan.packet_uploads(), moved.packet_uploads());
    assert_eq!(plan.receiver_map(), moved.receiver_map());
    assert_eq!(plan.receiver_map(), &[0, 1, 2, 3, 4, 5]);
    assert_eq!(plan.groups(Stage::Resolve, false), 6);
    assert_eq!(plan.groups(Stage::Trace, false), 6);
    let words = plan.scene_words();
    assert_eq!(words[0], 6);
    assert_eq!(words[23], 4_096);
    let geometry = &words[words[22] as usize..];
    assert_eq!(geometry[1], 2);
    assert_eq!(geometry[2], 0);
    let [(zero, header), (offset, tail)] = plan.packet_uploads();
    assert_eq!(header[0], 6);
    assert_eq!(header[1], 512);
    assert_eq!(zero, 0);
    assert_eq!(offset, u64::from(header[5]) * 4);
    assert_eq!(
        offset + tail.len() as u64 * 4,
        plan.buffer_size(Buffer::Packet)
    );
    assert_eq!(plan.buffer_size(Buffer::Scene), words.len() as u64 * 4);
    assert_eq!(plan.buffer_size(Buffer::Lighting), 6 * 32);
    assert_eq!(plan.buffer_size(Buffer::Rays), 6 * 64 * 32);

    let mut emission = vertices;
    emission[3].emission = 3.0;
    let changed = Plan::from_frame(frame(&emission), 64)?.unwrap();
    assert_ne!(plan.scene_words(), changed.scene_words());
    assert_eq!(plan.packet_uploads(), changed.packet_uploads());
    Ok(())
}

#[test]
fn sparse_radiance_bounds_invalid_or_empty_work() -> anyhow::Result<()> {
    let vertices = triangle(0.0, 0.0);
    assert!(Plan::from_frame(frame(&vertices), 64)?.is_none());
    assert!(Plan::from_frame(frame(&vertices), 63).is_err());
    assert!(Plan::from_frame(frame(&vertices), 257).is_err());
    let mut degenerate = triangle(1.0, 2.0);
    degenerate[1].position = degenerate[0].position;
    assert!(Plan::from_frame(frame(&degenerate), 128)?.is_none());
    for stage in Stage::ALL {
        assert!(stage.shader().contains(stage.entry(false)));
        assert!(stage.shader().contains(stage.entry(true)));
        assert_eq!(stage.bindings()[0].0, 0);
    }
    Ok(())
}

#[test]
fn compute_capacity_reuses_variable_ranges_within_plan_and_device_limits() -> anyhow::Result<()> {
    let vertices = triangle(1.0, 1.0);
    let mut plan = Plan::from_frame(frame(&vertices), 64)?.unwrap();
    plan.sizes = [1000, 2048, 1500, 3000, 2048, 96];
    let device_limit = 1 << 28;
    let first = plan.buffer_capacities(None, device_limit);
    assert_eq!(first, [1024, 2048, 2048, 4096, 2048, 96]);
    plan.sizes[Buffer::Scene as usize] = 1012;
    plan.sizes[Buffer::Tallies as usize] = 1920;
    plan.sizes[Buffer::Packet as usize] = 3840;
    assert_eq!(plan.buffer_capacities(Some(first), device_limit), first);
    assert_eq!(plan.buffer_capacities(Some(first), 4000)[3], 3840);

    let scatter = 20 * plan.receiver_map.len() as u64;
    plan.sizes[Buffer::Spatial as usize] +=
        super::WORKLOAD_LIMIT - scatter - plan.sizes.iter().sum::<u64>();
    assert_eq!(
        plan.buffer_capacities(Some(first), device_limit),
        plan.sizes
    );
    assert_eq!(plan.buffer_capacities(None, device_limit), plan.sizes);
    Ok(())
}

#[test]
fn sparse_radiance_clear_dispatch_fits_a_wide_workload() -> anyhow::Result<()> {
    let mut vertices = Vec::new();
    for i in 0..420 {
        let mut triangle = triangle(0.0, 32.0);
        let base = i as f32 * 16.0;
        for (vertex, [x, z]) in triangle
            .iter_mut()
            .zip([[0.0, 0.0], [4.0, 0.0], [0.0, 4.0]])
        {
            vertex.position = [base + x, 0.0, z];
        }
        vertices.extend(triangle);
    }
    let plan = Plan::from_frame(frame(&vertices), 64)?.unwrap();
    let bins = plan.scene_words()[3];
    let sites = u64::from(plan.scene_words()[2]);
    assert!(sites * 64 * 4 <= plan.buffer_size(Buffer::Rays));
    assert!(plan.packet_uploads()[0].1[2] >= 128);
    assert!((5 * bins).div_ceil(64) > 65_535);
    assert_eq!(plan.groups(Stage::Clear, false), bins.div_ceil(64));
    assert!(
        Stage::ALL
            .into_iter()
            .all(|stage| plan.groups(stage, true) <= 65_535)
    );
    Ok(())
}

#[test]
fn sparse_radiance_rejects_a_site_that_can_overflow() {
    let vertices = (0..44)
        .flat_map(|index| {
            let x = index as f32 * 0.001;
            triangle(0.0, 32.0)
                .into_iter()
                .zip([[x, 0.0], [x, 0.15], [x + 0.1, 0.0]])
                .map(|(mut vertex, [x, z])| {
                    vertex.position = [x, 0.0, z];
                    vertex
                })
        })
        .collect::<Vec<_>>();
    assert!(
        Plan::from_frame(frame(&vertices), 256)
            .err()
            .expect("the shared site can exceed u32 accumulation")
            .to_string()
            .contains("interval accumulation range")
    );
}

#[test]
fn hdr_radiance_resolves_before_shade_and_is_absent_from_normal_diagnostics() -> anyhow::Result<()>
{
    use std::sync::Arc;

    use crate::{FrameOutput, LightingResource, LightingStage, Usage, lighting_plan_for_frame};

    let vertices = [triangle(0.0, 0.0), triangle(1.0, 2.0)].concat();
    let mut scene = frame(&vertices);
    let plan = Arc::new(Plan::from_flat_vertices(&vertices, 64)?.unwrap());
    assert!(!lighting_plan_for_frame(FrameOutput::Readback, scene, None).uses_radiance_3d());
    scene.lighting.as_mut().unwrap().radiance_3d = Some(&plan);
    scene.validate()?;
    let graph = lighting_plan_for_frame(FrameOutput::Readback, scene, None);
    assert!(graph.uses_radiance_3d());
    let stages: Vec<_> = graph.steps().map(|(stage, _)| stage).collect();
    let resolve = stages
        .iter()
        .position(|&stage| stage == LightingStage::Radiance3d)
        .unwrap();
    assert_eq!(stages[resolve + 1], LightingStage::Shade);
    let passes = graph.graph().passes();
    let [(resource, Usage::StorageWrite)] = passes[resolve].writes() else {
        panic!("radiance pass must write a vertex stream");
    };
    assert_eq!(
        graph.resource(*resource),
        Some(LightingResource::RadianceVertices)
    );
    assert!(
        passes[resolve + 1]
            .reads()
            .contains(&(*resource, Usage::Vertex))
    );

    let mut normals = scene;
    normals.lighting.as_mut().unwrap().uniforms.settings[2] = 2.0;
    assert!(!lighting_plan_for_frame(FrameOutput::Readback, normals, None).uses_radiance_3d());

    let smaller = Arc::new(Plan::from_flat_vertices(&vertices[3..], 64)?.unwrap());
    scene.lighting.as_mut().unwrap().radiance_3d = Some(&smaller);
    assert!(scene.validate().is_err());
    Ok(())
}

#[test]
fn material_transport_without_sidecars_keeps_the_flat_packet() -> anyhow::Result<()> {
    let receiver = triangle(0.0, 0.0);
    let emitter = triangle(1.0, 2.0);
    let vertices = [receiver, emitter].concat();
    let mut blend = material(&emitter);
    blend.triangle.alpha = AlphaMode::Blend;
    blend.emissive = Some(TextureSample {
        texture: usize::MAX,
        sampler: TextureSampler::default(),
    });
    for vertex in &mut blend.triangle.vertices {
        vertex.emissive = [f32::INFINITY; 3];
    }

    let flat = Plan::from_flat_vertices(&vertices, 64)?.unwrap();
    let materials = [blend];
    let plan = Plan::from_material_triangles(&vertices, &materials, &[], 64)?.unwrap();
    assert_eq!(plan.scene_words(), flat.scene_words());
    assert_eq!(plan.packet_uploads(), flat.packet_uploads());
    assert_eq!(plan.receiver_map(), flat.receiver_map());
    assert_eq!(geometry(&plan)[6], 0);
    assert!(Plan::from_material_triangles(&receiver, &[blend], &[], 64)?.is_none());
    assert!(Plan::from_material_triangles(&[], &materials, &[], 64)?.is_none());
    let oversized = vec![blend; MAX_TRANSPORT_TRIANGLES];
    assert!(Plan::from_material_triangles(&receiver, &oversized, &[], 64).is_err());
    Ok(())
}

#[test]
fn material_transport_packs_bvh_ordered_sidecars_and_shared_images() -> anyhow::Result<()> {
    let receiver = triangle(0.0, 0.0);
    let mut materials = std::array::from_fn::<_, 9, _>(|index| {
        let x = (8 - index) as f32;
        let mut material = material(&triangle(1.0, 2.0));
        for vertex in &mut material.triangle.vertices {
            vertex.position[0] += x;
        }
        material
    });
    materials[1].triangle.alpha = AlphaMode::Blend;
    materials[3].triangle.vertices = [materials[3].triangle.vertices[0]; 3];
    materials[0].triangle.alpha = AlphaMode::Mask;
    materials[0].alpha_cutoff = 0.625;
    materials[0].emissive_uvs = [[-0.25, 0.25], [0.125, 1.25], [0.375, 0.625]];
    let mask_uvs = [[1.25, 0.125], [0.75, -0.375], [0.25, -0.625]];
    let alphas = [0.25, 0.5, 1.0];
    for ((vertex, uv), alpha) in materials[0]
        .triangle
        .vertices
        .iter_mut()
        .zip(mask_uvs)
        .zip(alphas)
    {
        vertex.uv = uv;
        vertex.color[3] = alpha;
    }
    let mask = TextureSample {
        texture: 0,
        sampler: TextureSampler {
            address_u: TextureAddressMode::Repeat,
            address_v: TextureAddressMode::MirrorRepeat,
            mag_filter: TextureFilter::Linear,
            ..TextureSampler::default()
        },
    };
    let emissive = TextureSample {
        texture: 0,
        sampler: TextureSampler {
            address_u: TextureAddressMode::MirrorRepeat,
            ..TextureSampler::default()
        },
    };
    materials[0].mask = Some(mask);
    materials[0].emissive = Some(emissive);
    materials[7].triangle.alpha = AlphaMode::Coverage;
    materials[7].alpha_cutoff = 0.375;
    materials[8].mask = Some(mask);
    materials[8].emissive = Some(TextureSample {
        texture: 1,
        ..emissive
    });
    let textures = [
        TransportTexture {
            width: 2,
            height: 1,
            srgb: true,
            rgba8: &[0x11, 0x22, 0x33, 0x44, 0x57, 0x68, 0x79, 0x8a],
        },
        TransportTexture {
            width: 1,
            height: 1,
            srgb: false,
            rgba8: &[0x12, 0x34, 0x56, 0x78],
        },
    ];

    let plan = Plan::from_material_triangles(&receiver, &materials, &textures, 64)?.unwrap();
    let geometry = geometry(&plan);
    let ids: Vec<_> = super::geometry::authored_ids(geometry).collect();
    let mut sorted = ids.clone();
    sorted.sort_unstable();
    assert_eq!(sorted, [0, 1, 3, 5, 6, 7, 8, 9]);
    assert_ne!(ids, sorted);
    assert_eq!(geometry[1], 8);
    assert_eq!(geometry[6], geometry[5]);
    let sidecars = geometry[6] as usize;
    let image = sidecars + 8 * 20;
    let second = image + 6;
    assert_eq!(
        &geometry[image..second],
        &[2, 1, 1, image as u32 + 4, 0x4433_2211, 0x8a79_6857]
    );
    assert_eq!(
        &geometry[second..],
        &[1, 1, 0, second as u32 + 4, 0x7856_3412]
    );
    assert_eq!(
        plan.buffer_size(Buffer::Scene),
        plan.scene_words().len() as u64 * 4
    );

    let sidecar = |id| {
        let slot = ids.iter().position(|value| *value == id).unwrap();
        &geometry[sidecars + slot * 20..sidecars + (slot + 1) * 20]
    };
    let flat = sidecar(0);
    assert_eq!(&flat[..14], &[0; 14]);
    assert_eq!(&flat[14..17], &[1.0_f32.to_bits(); 3]);
    assert_eq!(&flat[17..], &[(-1.0_f32).to_bits(), 0, 0]);
    let masked = sidecar(1);
    assert_eq!(&masked[..2], &[image as u32; 2]);
    assert_eq!(
        masked[2..8].as_chunks::<2>().0,
        &mask_uvs.map(|uv| uv.map(f32::to_bits))
    );
    assert_eq!(
        masked[8..14].as_chunks::<2>().0,
        &materials[0].emissive_uvs.map(|uv| uv.map(f32::to_bits)),
    );
    assert_eq!(&masked[14..17], &alphas.map(f32::to_bits));
    assert_eq!(
        &masked[17..],
        &[0.625_f32.to_bits(), 1 | (2 << 2) | (1 << 4), 2]
    );
    assert_eq!(&sidecar(8)[..2], &[0, 0]);
    assert_eq!(sidecar(8)[17], 0.375_f32.to_bits());
    assert_eq!(&sidecar(9)[..2], &[0, second as u32]);
    assert_eq!(sidecar(9)[17], (-1.0_f32).to_bits());
    Ok(())
}

#[test]
fn material_transport_rejects_invalid_referenced_data() {
    let vertices = triangle(0.0, 0.0);
    let mut masked = material(&triangle(1.0, 2.0));
    masked.triangle.alpha = AlphaMode::Mask;
    let sample = TextureSample {
        texture: 0,
        sampler: TextureSampler::default(),
    };
    masked.mask = Some(sample);
    masked.emissive = Some(sample);
    let texture = TransportTexture {
        width: 1,
        height: 1,
        srgb: false,
        rgba8: &[255; 4],
    };
    let error = |material, textures: &[TransportTexture<'_>]| {
        Plan::from_material_triangles(&vertices, &[material], textures, 64)
            .err()
            .expect("invalid material input should fail")
            .to_string()
    };
    assert!(error(masked, &[]).contains("missing texture"));
    assert!(error(masked, &[texture; MAX_TRANSPORT_TEXTURES + 1]).contains("count budget"));
    assert!(
        error(
            masked,
            &[TransportTexture {
                width: 0,
                ..texture
            }]
        )
        .contains("dimensions")
    );
    assert!(
        error(
            masked,
            &[TransportTexture {
                width: u32::MAX,
                ..texture
            }]
        )
        .contains("dimensions")
    );
    assert!(
        error(
            masked,
            &[TransportTexture {
                rgba8: &[0; 3],
                ..texture
            }]
        )
        .contains("RGBA8")
    );
    let oversized = TransportTexture {
        width: MAX_TRANSPORT_TEXTURE_DIMENSION,
        height: MAX_TRANSPORT_TEXTURE_DIMENSION,
        ..texture
    };
    assert!(error(masked, &[oversized]).contains("texel budget"));

    let mut invalid = masked;
    invalid.alpha_cutoff = f32::NAN;
    assert!(error(invalid, &[texture]).contains("alpha cutoff"));
    let mut invalid = masked;
    invalid.triangle.vertices[0].uv[0] = f32::INFINITY;
    assert!(error(invalid, &[texture]).contains("texture coordinates"));
    let mut invalid = masked;
    invalid.emissive_uvs[0][0] = f32::MAX;
    assert!(error(invalid, &[texture]).contains("texture coordinates"));
    let mut invalid = masked;
    invalid.triangle.vertices[0].color[3] = -0.25;
    assert!(error(invalid, &[texture]).contains("vertex alpha"));
}
