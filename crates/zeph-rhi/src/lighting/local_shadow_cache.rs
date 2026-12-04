use std::sync::Arc;

use crate::{
    Draw, Frame, LightingVertex, MAX_LOCAL_SHADOW_FACES, ResidentVisibilityInstances,
    TextureHandle, VisibilityMesh,
};

type Matrix = [[f32; 4]; 4];

#[derive(Default)]
pub struct LocalShadowCache {
    atlas: Option<AtlasKey>,
    pending: Option<AtlasKey>,
    static_depth: Option<AtlasKey>,
    pending_static: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LocalShadowUpdate {
    #[default]
    Redraw,
    Reuse,
    Seed,
    Restore,
}

#[derive(Clone)]
struct AtlasKey {
    mesh: VisibilityMesh,
    instances: ResidentVisibilityInstances,
    draws: Box<[Draw]>,
    matrices: Box<[Matrix]>,
    flat_positions: Option<Arc<[[f32; 3]]>>,
}

struct AtlasInputs<'a> {
    mesh: &'a VisibilityMesh,
    instances: &'a ResidentVisibilityInstances,
    matrices: &'a [Matrix],
    flat: &'a [LightingVertex],
}

impl LocalShadowCache {
    /// Returns whether the atlas from a submitted frame can be sampled as-is.
    pub fn begin_frame(&mut self, frame: Frame<'_>) -> bool {
        self.begin(frame, false) == LocalShadowUpdate::Reuse
    }

    pub fn begin_frame_with_static_depth(&mut self, frame: Frame<'_>) -> LocalShadowUpdate {
        self.begin(frame, true)
    }

    fn begin(&mut self, frame: Frame<'_>, allow_static: bool) -> LocalShadowUpdate {
        self.pending = None;
        self.pending_static = false;
        if let Some(AtlasInputs {
            mesh,
            instances,
            matrices,
            flat,
        }) = atlas_inputs(&frame)
        {
            let geometry_matches = |atlas: &AtlasKey| {
                atlas.mesh.same_allocation(mesh)
                    && atlas.draws.as_ref() == frame.draws
                    && bytemuck::cast_slice::<Matrix, u8>(&atlas.matrices)
                        == bytemuck::cast_slice::<Matrix, u8>(matrices)
            };
            let matching_flat = self
                .atlas
                .as_ref()
                .and_then(|atlas| atlas.flat_positions.as_ref())
                .filter(|positions| {
                    positions.len() == flat.len()
                        && positions.iter().zip(flat).all(|(cached, vertex)| {
                            bytemuck::bytes_of(cached) == bytemuck::bytes_of(&vertex.position)
                        })
                });
            if self.atlas.as_ref().is_some_and(|atlas| {
                atlas.instances.same_allocation(instances)
                    && geometry_matches(atlas)
                    && (matching_flat.is_some()
                        || (flat.is_empty() && atlas.flat_positions.is_none()))
            }) {
                return LocalShadowUpdate::Reuse;
            }
            self.pending = Some(AtlasKey {
                mesh: mesh.clone(),
                instances: instances.clone(),
                draws: frame.draws.into(),
                matrices: matrices.into(),
                flat_positions: matching_flat.cloned().or_else(|| {
                    (!flat.is_empty()).then(|| flat.iter().map(|vertex| vertex.position).collect())
                }),
            });
            self.atlas = None;
            // Copying the atlas can cost more than rasterizing the terrain.
            if allow_static
                && flat.is_empty()
                && instances
                    .motion_partition()
                    .is_some_and(|partition| partition.has_static_casters())
            {
                if self.static_depth.as_ref().is_some_and(|atlas| {
                    geometry_matches(atlas) && atlas.instances.shares_static_poses(instances)
                }) {
                    return LocalShadowUpdate::Restore;
                }
                self.static_depth = None;
                self.pending_static = true;
                return LocalShadowUpdate::Seed;
            }
        }
        self.atlas = None;
        self.static_depth = None;
        LocalShadowUpdate::Redraw
    }

    /// Records that the pending atlas writes were submitted.
    pub fn commit(&mut self) {
        if let Some(atlas) = self.pending.take() {
            if self.pending_static {
                self.static_depth = Some(atlas.clone());
            }
            self.atlas = Some(atlas);
        }
        self.pending_static = false;
    }

    pub fn has_pending_writes(&self) -> bool {
        self.pending.is_some()
    }

    pub fn invalidate(&mut self) {
        *self = Self::default();
    }

    pub fn retire_texture(&mut self, texture: TextureHandle) {
        if [&self.atlas, &self.static_depth, &self.pending]
            .into_iter()
            .flatten()
            .any(|atlas| {
                atlas
                    .draws
                    .iter()
                    .flat_map(Draw::textures)
                    .any(|handle| handle == texture)
            })
        {
            self.invalidate();
        }
    }
}

fn atlas_inputs<'a>(frame: &'a Frame<'_>) -> Option<AtlasInputs<'a>> {
    let lighting = frame.lighting.as_ref()?;
    let visibility = frame.visibility?;
    let faces = lighting.local_shadow_face_count() as usize;
    if faces == 0 || faces > MAX_LOCAL_SHADOW_FACES {
        return None;
    }
    Some(AtlasInputs {
        mesh: visibility.mesh()?,
        instances: visibility.resident_instances()?,
        matrices: &lighting.uniforms.local_shadows.matrices[..faces],
        flat: lighting.vertices,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        AlphaMode, DrawTexture, LightingFrame, LightingUniforms, TextureSlots, VisibilityFrame,
        VisibilityInstance, VisibilityView,
    };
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
                radiance_3d: None,
                material_decals: None,
                uniforms,
                vertices: &[],
                environment: None,
            }),
            project_surfaces: &[],
            terrain: None,
            radiance_2d: None,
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

    #[test]
    fn static_local_depth_tracks_pose_ownership_materials_and_submission() -> anyhow::Result<()> {
        use LocalShadowUpdate::*;
        let mesh = VisibilityMesh::new(
            vec![[0., 0., 0., 1.], [1., 0., 0., 1.], [0., 1., 0., 1.]],
            vec![0, 1, 2],
        )?;
        let instance = VisibilityInstance {
            center_half_size: [0.0, 0.0, 0.5, 0.1],
            color: [1.0; 4],
        };
        let groups = vec![vec![instance, instance]];
        let original =
            ResidentVisibilityInstances::new_partitioned_authored_groups(groups.clone(), [1])?;
        let new_scene = ResidentVisibilityInstances::new_partitioned_authored_groups(groups, [1])?;
        let mut poses = original.as_slice().to_vec();
        poses[1].center_half_size[0] = 0.25;
        let moving = original.with_moved_instances(poses)?;
        let identity = std::array::from_fn(|i| std::array::from_fn(|j| f32::from(i == j)));
        let mut uniforms = LightingUniforms::zeroed();
        uniforms.local_shadows.counts[0] = 1;
        uniforms.local_shadows.matrices[0] = identity;
        let mut textures = TextureSlots::default();
        let cutout = textures.insert(());
        let unrelated = textures.insert(());
        let draw = [Draw {
            first_vertex: 0,
            vertex_count: 3,
            texture: Some(DrawTexture::Sprite(cutout)),
            alpha: AlphaMode::Mask,
        }];
        let view = VisibilityView::new(identity)?;
        let frame = Frame {
            clear: [0.; 4],
            vertices: &[],
            material_details: &[],
            material_uvs: &[],
            draws: &draw,
            lighting: Some(LightingFrame {
                radiance_3d: None,
                material_decals: None,
                uniforms,
                vertices: &[],
                environment: None,
            }),
            project_surfaces: &[],
            terrain: None,
            radiance_2d: None,
            visibility: Some(VisibilityFrame::with_mesh(view, &mesh, &original)),
        };
        let moved = Frame {
            visibility: Some(VisibilityFrame::with_mesh(view, &mesh, &moving)),
            ..frame
        };
        let mut cache = LocalShadowCache::default();
        assert_eq!(cache.begin_frame_with_static_depth(frame), Seed);
        assert_eq!(cache.begin_frame_with_static_depth(moved), Seed);
        cache.commit();
        assert_eq!(cache.begin_frame_with_static_depth(moved), Reuse);
        cache.retire_texture(unrelated);
        assert_eq!(cache.begin_frame_with_static_depth(frame), Restore);
        assert_eq!(cache.begin_frame_with_static_depth(frame), Restore);
        cache.commit();
        cache.retire_texture(cutout);
        assert_eq!(cache.begin_frame_with_static_depth(frame), Seed);
        cache.commit();
        let new_frame = Frame {
            visibility: Some(VisibilityFrame::with_mesh(view, &mesh, &new_scene)),
            ..frame
        };
        assert_eq!(cache.begin_frame_with_static_depth(new_frame), Seed);
        cache.commit();
        let mut changed_light = new_frame;
        changed_light
            .lighting
            .as_mut()
            .unwrap()
            .uniforms
            .local_shadows
            .matrices[0][3][0] = 1.0;
        assert_eq!(cache.begin_frame_with_static_depth(changed_light), Seed);
        let mut no_light = frame;
        no_light
            .lighting
            .as_mut()
            .unwrap()
            .uniforms
            .local_shadows
            .counts[0] = 0;
        assert_eq!(cache.begin_frame_with_static_depth(no_light), Redraw);
        cache.commit();
        assert_eq!(cache.begin_frame_with_static_depth(changed_light), Seed);
        Ok(())
    }

    #[test]
    fn mixed_atlas_reuses_exact_flat_positions_and_invalidates_geometry_changes()
    -> anyhow::Result<()> {
        use LocalShadowUpdate::*;

        let mesh = VisibilityMesh::new(
            vec![[0., 0., 0., 1.], [1., 0., 0., 1.], [0., 1., 0., 1.]],
            vec![0, 1, 2],
        )?;
        let instance = VisibilityInstance {
            center_half_size: [0.0, 0.0, 0.5, 0.1],
            color: [1.0; 4],
        };
        let original = ResidentVisibilityInstances::new_partitioned_authored_groups(
            vec![vec![instance]],
            [0],
        )?;
        let moved = original.with_moved_instances(vec![VisibilityInstance {
            center_half_size: [0.5, 0.0, 0.5, 0.1],
            ..instance
        }])?;
        let hidden = moved.with_inactive_slots(&[0])?;
        let flat = [
            LightingVertex {
                position: [0., 0., 0.],
                ..Default::default()
            },
            LightingVertex {
                position: [1., 0., 0.],
                ..Default::default()
            },
            LightingVertex {
                position: [0., 1., 0.],
                ..Default::default()
            },
        ];
        let mut sculpted = flat;
        sculpted[0].position[2] = 0.2;
        let mut shaded = flat;
        shaded[0].albedo_metallic[0] = 1.0;
        let mut uniforms = LightingUniforms::zeroed();
        uniforms.local_shadows.counts[0] = 1;
        let identity = std::array::from_fn(|i| std::array::from_fn(|j| f32::from(i == j)));
        uniforms.local_shadows.matrices[0] = identity;
        let view = VisibilityView::new(identity)?;
        let frame = |instances, vertices| Frame {
            clear: [0.; 4],
            vertices: &[],
            material_details: &[],
            material_uvs: &[],
            draws: &[],
            lighting: Some(LightingFrame {
                radiance_3d: None,
                material_decals: None,
                uniforms,
                vertices,
                environment: None,
            }),
            project_surfaces: &[],
            terrain: None,
            radiance_2d: None,
            visibility: Some(VisibilityFrame::with_mesh(view, &mesh, instances)),
        };
        let mut cache = LocalShadowCache::default();
        assert_eq!(
            cache.begin_frame_with_static_depth(frame(&original, &[])),
            Redraw
        );
        assert_eq!(
            cache.begin_frame_with_static_depth(frame(&original, &flat)),
            Redraw
        );
        cache.commit();
        assert_eq!(
            cache.begin_frame_with_static_depth(frame(&original, &shaded)),
            Reuse
        );
        assert_eq!(
            cache.begin_frame_with_static_depth(frame(&moved, &flat)),
            Redraw
        );
        cache.commit();
        assert_eq!(
            cache.begin_frame_with_static_depth(frame(&hidden, &flat)),
            Redraw
        );
        cache.commit();
        assert_eq!(
            cache.begin_frame_with_static_depth(frame(&hidden, &sculpted)),
            Redraw
        );
        assert_eq!(
            cache.begin_frame_with_static_depth(frame(&hidden, &sculpted)),
            Redraw
        );
        cache.commit();
        assert_eq!(
            cache.begin_frame_with_static_depth(frame(&hidden, &sculpted)),
            Reuse
        );
        assert_eq!(
            cache.begin_frame_with_static_depth(frame(&hidden, &flat)),
            Redraw
        );
        assert!(!cache.begin_frame(frame(&hidden, &flat)));
        cache.commit();
        assert!(cache.begin_frame(frame(&hidden, &flat)));
        assert!(!cache.begin_frame(frame(&hidden, &[])));
        Ok(())
    }
}
