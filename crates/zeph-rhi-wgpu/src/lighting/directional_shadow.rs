use zeph_rhi::{AlphaMode, Draw, Frame, FrameOutput, ResidentVisibilityInstances, VisibilityMesh};

use super::Lighting;
use crate::visibility::Visibility;

type Matrix = [[u32; 4]; 4];

#[derive(Default)]
pub(super) struct Cache {
    key: Option<Key>,
    submitted: bool,
    refresh_tile: Option<u32>,
}

struct Key {
    mesh: VisibilityMesh,
    instances: ResidentVisibilityInstances,
    draws: Vec<Draw>,
    matrices: [Option<Matrix>; 2],
    slots: [Option<Vec<u32>>; 2],
}

struct Inputs<'a> {
    mesh: &'a VisibilityMesh,
    instances: &'a ResidentVisibilityInstances,
    draws: &'a [Draw],
    matrices: [Option<Matrix>; 2],
    slots: [Option<&'a [u32]>; 2],
}

impl<'a> Inputs<'a> {
    fn new(frame: Frame<'a>, output: FrameOutput, visibility: &'a Visibility) -> Option<Self> {
        let scene = frame.lighting?;
        let batch = frame.visibility?;
        let mesh = batch.mesh()?;
        let instances = batch.resident_instances()?;
        if !matches!(output, FrameOutput::Surface | FrameOutput::Readback)
            || !scene.needs_directional_shadow_depth()
            || !scene.vertices.is_empty()
            || frame.terrain.is_some()
            || mesh.wide_indices().is_none()
            || !cacheable_instances(instances)
            || !frame
                .draws
                .iter()
                .any(|draw| draw.alpha != AlphaMode::Blend)
        {
            return None;
        }
        let cascaded = scene.uses_cascaded_shadows();
        let matrices = [
            Some(bytemuck::cast(scene.uniforms.light_matrix)),
            cascaded.then(|| bytemuck::cast(scene.uniforms.shadow_cascades.far_matrix)),
        ];
        // Receiver culling can change casters even when both light projections stay fixed.
        let slots = visibility.directional_casters(cascaded)?;
        Some(Self {
            mesh,
            instances,
            draws: frame.draws,
            matrices,
            slots,
        })
    }
}

fn cacheable_instances(instances: &ResidentVisibilityInstances) -> bool {
    // Static affine placements also occupy motion slots. The key compares their basis allocation.
    !instances.has_motion_slots()
        || instances
            .motion_partition()
            .is_some_and(|p| p.moving_slots().len() == instances.bases().len())
}

impl Key {
    fn reusable(&self, input: &Inputs<'_>) -> [bool; 2] {
        let compatible = self.matrices[1].is_some() == input.matrices[1].is_some()
            && self.mesh.same_allocation(input.mesh)
            && self.instances.same_allocation(input.instances)
            && self.instances.shares_authored_slot_order(input.instances)
            && self.draws == input.draws;
        std::array::from_fn(|i| {
            compatible
                && self.matrices[i] == input.matrices[i]
                && self.slots[i].as_deref() == input.slots[i]
        })
    }
}

impl Cache {
    fn commit(&mut self) {
        self.submitted = self.key.is_some();
    }

    fn begin(&mut self, input: Option<Inputs<'_>>) -> bool {
        let Some(input) = input else {
            *self = Self::default();
            return false;
        };
        self.refresh_tile = None;
        if self.submitted
            && let Some(key) = &self.key
        {
            match key.reusable(&input) {
                [true, true] => return true,
                [false, true] if input.matrices[1].is_some() => self.refresh_tile = Some(0),
                [true, false] if input.matrices[1].is_some() => self.refresh_tile = Some(1),
                _ => {}
            }
        }
        self.submitted = false;
        let (mut draws, mut slots) = self
            .key
            .take()
            .map(|key| (key.draws, key.slots))
            .unwrap_or_default();
        input.draws.clone_into(&mut draws);
        for (saved, current) in slots.iter_mut().zip(input.slots) {
            if let Some(ids) = current {
                ids.clone_into(saved.get_or_insert_default());
            } else {
                *saved = None;
            }
        }
        self.key = Some(Key {
            mesh: input.mesh.clone(),
            instances: input.instances.clone(),
            draws,
            matrices: input.matrices,
            slots,
        });
        false
    }
}

pub(super) fn tile_clear(device: &wgpu::Device) -> wgpu::RenderPipeline {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("Clear one shadow cascade"),
        source: wgpu::ShaderSource::Wgsl(
            r#"
            @vertex fn clear(@builtin(vertex_index) i:u32) -> @builtin(position) vec4f {
                let p = vec2f(f32((i << 1u) & 2u), f32(i & 2u));
                return vec4f(2.0*p-1.0,0.0,1.0);
            }"#
            .into(),
        ),
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("Shadow tile reverse-Z clear"),
        layout: None,
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("clear"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: super::DEPTH_FORMAT,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::Always),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        primitive: Default::default(),
        multisample: Default::default(),
        fragment: None,
        multiview_mask: None,
        cache: None,
    })
}

impl Lighting {
    pub(crate) fn begin_directional_shadow(
        &self,
        frame: Frame<'_>,
        output: FrameOutput,
        visibility: &Visibility,
    ) -> bool {
        self.directional_shadow
            .borrow_mut()
            .begin(Inputs::new(frame, output, visibility))
    }

    pub(super) fn directional_tile_to_refresh(&self) -> Option<u32> {
        self.directional_shadow.borrow().refresh_tile
    }

    pub(crate) fn has_pending_directional_shadow(&self) -> bool {
        let cache = self.directional_shadow.borrow();
        cache.key.is_some() && !cache.submitted
    }

    pub(crate) fn commit_directional_shadow(&self) {
        self.directional_shadow.borrow_mut().commit();
    }

    pub(crate) fn invalidate_directional_shadow(&mut self) {
        *self.directional_shadow.get_mut() = Cache::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zeph_rhi::VisibilityInstance;

    #[test]
    fn static_bases_reuse_shadows_until_a_transform_changes() -> anyhow::Result<()> {
        use zeph_rhi::{VisibilityBasis, VisibilityBasisUpdate};
        let mesh = VisibilityMesh::new(
            vec![[0., 0., 0., 1.], [1., 0., 0., 1.], [0., 1., 0., 1.]],
            vec![0, 1, 2],
        )?;
        let pose = VisibilityInstance {
            center_half_size: [0., 0., 0., 1.],
            color: [1.; 4],
        };
        let rest =
            ResidentVisibilityInstances::new_partitioned_authored_groups(vec![vec![pose; 2]], [1])?;
        assert!(!cacheable_instances(&rest));
        let rotated = |sign: f32| {
            let basis =
                VisibilityBasis::from_columns([[0., sign, 0.], [-sign, 0., 0.], [0., 0., 1.]])?;
            rest.with_rest_basis_updates(&[VisibilityBasisUpdate {
                slot: 1,
                bounds: pose.center_half_size,
                basis: Some(basis),
            }])
        };
        let first = rotated(1.)?;
        let second = rotated(-1.)?;
        assert!(cacheable_instances(&first));
        assert!(!cacheable_instances(&first.with_motion_partition([0, 1])?));
        let mut cache = Cache::default();
        let mut begin = |instances: &ResidentVisibilityInstances| {
            let hit = cache.begin(Some(Inputs {
                mesh: &mesh,
                instances,
                draws: &[],
                matrices: [Some([[0; 4]; 4]), None],
                slots: [None, None],
            }));
            cache.commit();
            hit
        };
        assert!(!begin(&first));
        assert!(begin(&first));
        assert!(!begin(&second));
        Ok(())
    }

    #[test]
    fn reuse_requires_submission_and_identical_casters_in_both_tiles() -> anyhow::Result<()> {
        let mesh = VisibilityMesh::new(
            vec![[0., 0., 0., 1.], [1., 0., 0., 1.], [0., 1., 0., 1.]],
            vec![0, 1, 2],
        )?;
        let pose = VisibilityInstance {
            center_half_size: [0., 0., 0., 1.],
            color: [1.; 4],
        };
        let instances = ResidentVisibilityInstances::new_authored_groups(vec![vec![pose; 3]])?;
        let entry = |slots| {
            Some(Inputs {
                mesh: &mesh,
                instances: &instances,
                draws: &[],
                matrices: [Some([[0; 4]; 4]); 2],
                slots,
            })
        };
        let mut cache = Cache::default();
        let initial: [Option<&[u32]>; 2] = [Some(&[1, 2]), Some(&[0])];
        assert!(!cache.begin(entry(initial)));
        assert!(!cache.begin(entry(initial)));
        cache.commit();
        assert!(cache.begin(entry(initial)));
        for changed in [
            [Some(&[0, 2][..]), initial[1]],
            [initial[0], Some(&[1][..])],
            [None, initial[1]],
            [initial[0], Some(&[][..])],
        ] {
            assert!(!cache.begin(entry(changed)));
            assert_eq!(
                cache.refresh_tile,
                Some(u32::from(changed[0] == initial[0]))
            );
            // Aborted draws must neither publish the new key nor revive the previous key.
            assert!(!cache.begin(entry(initial)));
            assert_eq!(cache.refresh_tile, None);
            cache.commit();
            assert!(cache.begin(entry(initial)));
        }
        assert!(!cache.begin(None));
        assert!(!cache.begin(entry(initial)));
        Ok(())
    }
}
