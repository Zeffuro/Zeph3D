use crate::{Draw, Frame, MAX_LOCAL_SHADOW_FACES, ResidentVisibilityInstances, VisibilityMesh};

type Matrix = [[f32; 4]; 4];

#[derive(Default)]
pub struct LocalShadowCache {
    atlas: Option<AtlasKey>,
    pending: Option<AtlasKey>,
}

struct AtlasKey {
    mesh: VisibilityMesh,
    instances: ResidentVisibilityInstances,
    draws: Box<[Draw]>,
    matrices: Box<[Matrix]>,
}

impl LocalShadowCache {
    /// Returns whether the atlas from a submitted frame can be sampled as-is.
    pub fn begin_frame(&mut self, frame: Frame<'_>) -> bool {
        self.pending = None;
        if let Some((mesh, instances, matrices)) = atlas_inputs(&frame) {
            if self.atlas.as_ref().is_some_and(|atlas| {
                atlas.mesh.same_allocation(mesh)
                    && atlas.instances.same_allocation(instances)
                    && atlas.draws.as_ref() == frame.draws
                    && bytemuck::cast_slice::<Matrix, u8>(&atlas.matrices)
                        == bytemuck::cast_slice::<Matrix, u8>(matrices)
            }) {
                return true;
            }
            self.pending = Some(AtlasKey {
                mesh: mesh.clone(),
                instances: instances.clone(),
                draws: frame.draws.into(),
                matrices: matrices.into(),
            });
        }
        self.atlas = None;
        false
    }

    /// Records that the pending atlas writes were submitted.
    pub fn commit(&mut self) {
        if let Some(atlas) = self.pending.take() {
            self.atlas = Some(atlas);
        }
    }

    pub fn has_pending_writes(&self) -> bool {
        self.pending.is_some()
    }
}

fn atlas_inputs<'a>(
    frame: &'a Frame<'_>,
) -> Option<(
    &'a VisibilityMesh,
    &'a ResidentVisibilityInstances,
    &'a [Matrix],
)> {
    let lighting = frame.lighting.as_ref()?;
    let visibility = frame.visibility?;
    let faces = lighting.local_shadow_face_count() as usize;
    if faces == 0 || !lighting.vertices.is_empty() || faces > MAX_LOCAL_SHADOW_FACES {
        return None;
    }
    Some((
        visibility.mesh()?,
        visibility.resident_instances()?,
        &lighting.uniforms.local_shadows.matrices[..faces],
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{LightingFrame, LightingUniforms, VisibilityFrame, VisibilityView};
    use bytemuck::Zeroable;

    #[test]
    fn atlas_reuse_requires_submitted_world_space_inputs() -> anyhow::Result<()> {
        let mesh = VisibilityMesh::new(
            vec![[0., 0., 0., 1.], [1., 0., 0., 1.], [0., 1., 0., 1.]],
            vec![0, 1, 2],
        )?;
        let instances = ResidentVisibilityInstances::new(Vec::new())?;
        let identity = std::array::from_fn(|i| std::array::from_fn(|j| f32::from(i == j)));
        let mut uniforms = LightingUniforms::zeroed();
        uniforms.local_shadows.counts[0] = 1;
        uniforms.local_shadows.matrices[0] = identity;
        let frame = Frame {
            clear: [0.; 4],
            vertices: &[],
            material_details: &[],
            material_uvs: &[],
            draws: &[],
            lighting: Some(LightingFrame {
                uniforms,
                vertices: &[],
                environment: None,
            }),
            visibility: Some(VisibilityFrame::with_mesh(
                VisibilityView::new(identity)?,
                &mesh,
                &instances,
            )),
        };
        let mut cache = LocalShadowCache::default();
        assert!(!cache.begin_frame(frame));
        assert!(!cache.begin_frame(frame));
        cache.commit();
        let mut moved_camera = frame;
        moved_camera
            .lighting
            .as_mut()
            .unwrap()
            .uniforms
            .camera_matrix = identity;
        assert!(cache.begin_frame(moved_camera));
        let mut moved_light = moved_camera;
        moved_light
            .lighting
            .as_mut()
            .unwrap()
            .uniforms
            .local_shadows
            .matrices[0][3][0] = 2.;
        assert!(!cache.begin_frame(moved_light));
        cache.commit();
        assert!(cache.begin_frame(moved_light));
        assert!(!cache.begin_frame(moved_camera));
        assert!(!cache.begin_frame(moved_light));
        Ok(())
    }
}
