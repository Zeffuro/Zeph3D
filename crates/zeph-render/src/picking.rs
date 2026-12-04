use std::{collections::HashMap, ops::Range};

use glam::{DMat4, DVec2, DVec3, Mat4, Vec3, Vec4};
use zeph_rhi::{Extent, LightingVertex, Vertex};
use zeph_scene::EntityId;

use crate::{
    materials::View, presenter::authored_indexed::AuthoredIndexed, scene_lighting::PreparedLighting,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ViewportProjection {
    extent: Extent,
    clip: Mat4,
}

impl ViewportProjection {
    pub(super) fn new(extent: Extent, clip: Mat4) -> Self {
        Self { extent, clip }
    }

    pub(super) fn with_depth_scale(mut self, scale: f32) -> Self {
        self.clip.x_axis.z *= scale;
        self.clip.y_axis.z *= scale;
        self.clip.z_axis.z *= scale;
        self.clip.w_axis.z *= scale;
        self
    }

    pub fn extent(self) -> Extent {
        self.extent
    }

    pub fn clip_from_world(self) -> [[f32; 4]; 4] {
        self.clip.to_cols_array_2d()
    }

    /// Projects into render pixels, including points beyond the viewport's lateral edges.
    pub fn project(self, world: [f32; 3]) -> Option<[f64; 2]> {
        let clip = self.clip * Vec3::from_array(world).extend(1.0);
        if !clip.is_finite() || clip.w <= 0.0 || !(0.0..=clip.w).contains(&clip.z) {
            return None;
        }
        let point = DVec2::new(f64::from(clip.x), f64::from(clip.y)) / f64::from(clip.w);
        let pixel = (point * DVec2::new(0.5, -0.5) + 0.5) * extent_size(self.extent);
        Some(pixel.to_array())
    }

    pub(super) fn ground(self, cursor: [f64; 2]) -> Option<[f32; 2]> {
        let ndc = cursor_ndc(self.extent, cursor)?;
        let inverse = self.clip.as_dmat4().inverse();
        let near = unproject(inverse, ndc, 1.0)?;
        let ray = unproject(inverse, ndc, 0.5)? - near;
        let distance = -near.y / ray.y;
        let ground = (near + ray * distance).as_vec3();
        (distance.is_finite() && distance >= 0.0 && ground.is_finite())
            .then_some([ground.x, ground.z])
    }

    pub(super) fn pick_surface(self, vertices: &[Vertex], cursor: [f64; 2]) -> Option<[f32; 3]> {
        self.pick_triangles(vertices, cursor, |vertex| {
            Vec4::from_array(vertex.clip_position)
        })
    }

    pub(super) fn pick_lighting_surface(
        self,
        vertices: &[LightingVertex],
        cursor: [f64; 2],
    ) -> Option<[f32; 3]> {
        self.pick_triangles(vertices, cursor, |vertex| {
            self.clip * Vec3::from_array(vertex.position).extend(1.0)
        })
    }

    fn pick_triangles<T: Copy>(
        self,
        vertices: &[T],
        cursor: [f64; 2],
        project: impl Fn(T) -> Vec4,
    ) -> Option<[f32; 3]> {
        let ndc = cursor_ndc(self.extent, cursor)?;
        let depth = vertices
            .as_chunks::<3>()
            .0
            .iter()
            .filter_map(|triangle| depth_at(triangle.map(&project), ndc))
            .max_by(f32::total_cmp)?;
        let point = unproject(self.clip.as_dmat4().inverse(), ndc, f64::from(depth))?.as_vec3();
        point.is_finite().then(|| point.to_array())
    }
}

pub(super) fn unproject(inverse: DMat4, ndc: DVec2, depth: f64) -> Option<DVec3> {
    let point = inverse * glam::DVec4::new(ndc.x, ndc.y, depth, 1.0);
    (point.is_finite() && point.w != 0.0).then(|| point.truncate() / point.w)
}

pub(super) struct AuthoredGeometry {
    ids: HashMap<EntityId, String>,
    draws: Vec<PickDraw>,
    pub(super) view: Option<ViewportProjection>,
    pub(super) hdr_view: Option<View>,
}

struct PickDraw {
    entity: EntityId,
    sprite: Option<u32>,
    flat: Range<usize>,
    material: Range<usize>,
}

impl AuthoredGeometry {
    pub(super) fn indexed_frame<'a>(
        &'a self,
        extent: Extent,
        batch: &'a AuthoredIndexed,
        flat: &'a [LightingVertex],
        sprites: &'a [Vertex],
    ) -> Option<AuthoredPickFrame<'a>> {
        let view = self.view.filter(|view| view.extent == extent)?;
        Some(AuthoredPickFrame {
            geometry: self,
            source: PickSource::Hdr {
                flat,
                material: sprites,
                world_material_vertices: 0,
                camera: self.hdr_view?,
                indexed: Some(batch),
            },
            view,
        })
    }

    pub(super) fn name(&self, entity: EntityId) -> Option<&str> {
        self.ids.get(&entity).map(String::as_str)
    }

    pub(super) fn new(ids: HashMap<EntityId, String>) -> Self {
        Self {
            draws: Vec::with_capacity(ids.len()),
            ids,
            view: None,
            hdr_view: None,
        }
    }

    pub(super) fn entities(&self) -> impl Iterator<Item = (EntityId, &str)> {
        self.ids
            .iter()
            .map(|(&entity, authored_id)| (entity, authored_id.as_str()))
    }

    pub(super) fn reset(&mut self) {
        self.view = None;
        self.hdr_view = None;
        self.draws.clear();
    }

    pub(super) fn append(&mut self, instance: &zeph_scene::DrawInstance, vertices: Range<usize>) {
        self.append_hdr(instance, vertices, 0..0);
    }

    pub(super) fn append_hdr(
        &mut self,
        instance: &zeph_scene::DrawInstance,
        flat: Range<usize>,
        material: Range<usize>,
    ) {
        self.draws.push(PickDraw {
            entity: instance.entity,
            sprite: match instance.visual {
                zeph_scene::Visual::Sprite(slot) => Some(slot),
                _ => None,
            },
            flat,
            material,
        });
    }

    pub(super) fn frame<'a>(
        &'a self,
        extent: Extent,
        vertices: &'a [Vertex],
        lighting: Option<&'a PreparedLighting>,
    ) -> Option<AuthoredPickFrame<'a>> {
        let view = self.view.filter(|view| view.extent == extent)?;
        Some(AuthoredPickFrame {
            geometry: self,
            source: match lighting {
                Some(lighting) => PickSource::Hdr {
                    flat: &lighting.vertices,
                    material: &lighting.material_mesh.vertices,
                    world_material_vertices: lighting.material_mesh.details.len(),
                    camera: self.hdr_view?,
                    indexed: None,
                },
                None => PickSource::Clip(vertices),
            },
            view,
        })
    }
}

pub struct AuthoredPickFrame<'a> {
    geometry: &'a AuthoredGeometry,
    source: PickSource<'a>,
    view: ViewportProjection,
}

enum PickSource<'a> {
    Clip(&'a [Vertex]),
    Hdr {
        flat: &'a [LightingVertex],
        material: &'a [Vertex],
        world_material_vertices: usize,
        camera: View,
        indexed: Option<&'a AuthoredIndexed>,
    },
}

impl<'a> AuthoredPickFrame<'a> {
    pub fn view(&self) -> ViewportProjection {
        self.view
    }

    /// The cursor uses render pixels measured from the top left.
    pub fn pick(&self, cursor: [f64; 2]) -> Option<&'a str> {
        self.geometry.name(self.pick_depth(cursor)?.0)
    }

    pub fn surface_hit(&self, cursor: [f64; 2]) -> Option<[f32; 3]> {
        let (_, depth) = self.pick_depth(cursor)?;
        let point = unproject(
            self.view.clip.as_dmat4().inverse(),
            cursor_ndc(self.view.extent, cursor)?,
            f64::from(depth),
        )?
        .as_vec3();
        point.is_finite().then(|| point.to_array())
    }

    fn pick_depth(&self, cursor: [f64; 2]) -> Option<(EntityId, f32)> {
        self.closest_covered(cursor, |_, _| None)
    }

    pub(super) fn closest_covered<'mask>(
        &self,
        cursor: [f64; 2],
        mask: impl Fn(EntityId, u32) -> Option<&'mask crate::hybrid::SpriteTexture>,
    ) -> Option<(EntityId, f32)> {
        let mut selected = None;
        self.visit_hits(cursor, mask, |entity, depth| {
            if selected.is_none_or(|(_, best)| depth > best) {
                selected = Some((entity, depth));
            }
        })?;
        selected
    }

    pub fn overlapping(&self, cursor: [f64; 2]) -> Vec<&'a str> {
        let mut nearest = HashMap::<EntityId, f32>::new();
        let _ = self.visit_hits(
            cursor,
            |_, _| None,
            |entity, depth| {
                let best = nearest.entry(entity).or_default();
                *best = best.max(depth);
            },
        );
        let mut hits: Vec<_> = nearest
            .into_iter()
            .filter_map(|(entity, depth)| Some((self.geometry.name(entity)?, depth)))
            .collect();
        hits.sort_unstable_by(|(left_id, left), (right_id, right)| {
            right.total_cmp(left).then_with(|| left_id.cmp(right_id))
        });
        hits.into_iter().map(|(id, _)| id).collect()
    }

    fn visit_hits<'mask>(
        &self,
        cursor: [f64; 2],
        mask: impl Fn(EntityId, u32) -> Option<&'mask crate::hybrid::SpriteTexture>,
        mut hit: impl FnMut(EntityId, f32),
    ) -> Option<()> {
        let point = cursor_ndc(self.view.extent, cursor)?;
        for draw in &self.geometry.draws {
            let mut best = 0.0;
            let mask = draw.sprite.and_then(|slot| mask(draw.entity, slot));
            let mut record = |clip, vertices: Option<&[Vertex; 3]>| {
                if let Some((depth, weights)) = triangle_hit(clip, point)
                    && depth > best
                {
                    if let Some((mask, vertices)) = mask.zip(vertices) {
                        let uv = std::array::from_fn(|i| {
                            weights.dot(DVec3::from_array(vertices.map(|v| f64::from(v.uv[i]))))
                        });
                        if !mask.covers(uv) {
                            return;
                        }
                    }
                    best = depth;
                }
            };
            match self.source {
                PickSource::Clip(vertices) => {
                    for triangle in vertices[draw.flat.clone()].as_chunks::<3>().0 {
                        record(
                            triangle.map(|vertex| Vec4::from_array(vertex.clip_position)),
                            Some(triangle),
                        );
                    }
                }
                PickSource::Hdr {
                    flat,
                    material,
                    world_material_vertices,
                    camera,
                    ..
                } => {
                    for triangle in flat[draw.flat.clone()].as_chunks::<3>().0 {
                        record(
                            triangle.map(|vertex| {
                                camera.clip * Vec3::from_array(vertex.position).extend(1.0)
                            }),
                            None,
                        );
                    }
                    for triangle in material[draw.material.clone()].as_chunks::<3>().0 {
                        if draw.material.start >= world_material_vertices {
                            record(
                                triangle.map(|vertex| Vec4::from_array(vertex.clip_position)),
                                Some(triangle),
                            );
                            continue;
                        }
                        let points = triangle.map(|vertex| Vec3::from_slice(&vertex.clip_position));
                        if triangle[0].view_metallic[0] == 1.0 && !camera.front_face(points) {
                            continue;
                        }
                        record(
                            points.map(|point| camera.clip * point.extend(1.0)),
                            Some(triangle),
                        );
                    }
                }
            }
            if best > 0.0 {
                hit(draw.entity, best);
            }
        }
        if let PickSource::Hdr {
            camera,
            indexed: Some(batch),
            ..
        } = self.source
        {
            batch.visit_hits(camera, self.view.extent, cursor, hit)?;
        }
        Some(())
    }

    /// Eligibility is evaluated after depth testing so a visible locked entity still occludes.
    pub fn pick_if(
        &self,
        cursor: [f64; 2],
        eligible: impl FnOnce(&str) -> bool,
    ) -> Option<&'a str> {
        self.pick(cursor).filter(|id| eligible(id))
    }
}

fn extent_size(extent: Extent) -> DVec2 {
    DVec2::new(f64::from(extent.width), f64::from(extent.height))
}

pub(super) fn cursor_ndc(extent: Extent, cursor: [f64; 2]) -> Option<DVec2> {
    let bounds = extent_size(extent);
    let point = DVec2::from_array(cursor);
    if !extent.has_area()
        || !point.is_finite()
        || point.cmplt(DVec2::ZERO).any()
        || point.cmpge(bounds).any()
    {
        return None;
    }
    Some(point / bounds * DVec2::new(2.0, -2.0) + DVec2::new(-1.0, 1.0))
}

pub(super) fn depth_at(triangle: [Vec4; 3], ndc: DVec2) -> Option<f32> {
    triangle_hit(triangle, ndc).map(|(depth, _)| depth)
}

pub(super) fn triangle_hit(triangle: [Vec4; 3], ndc: DVec2) -> Option<(f32, DVec3)> {
    // Intersect in homogeneous clip space to retain triangles that cross the near plane.
    let [a, b, c] =
        triangle.map(|p| DVec2::new(f64::from(p.x), f64::from(p.y)) - ndc * f64::from(p.w));
    let weights = DVec3::new(b.perp_dot(c), c.perp_dot(a), a.perp_dot(b));
    let sum = weights.element_sum();
    if sum == 0.0 {
        return None;
    }
    let barycentric = weights / sum;
    if barycentric.min_element() < -1e-8 {
        return None;
    }
    let z = barycentric.dot(DVec3::from_array(triangle.map(|p| f64::from(p.z))));
    let w = barycentric.dot(DVec3::from_array(triangle.map(|p| f64::from(p.w))));
    (z > 0.0 && z <= w).then(|| ((z / w) as f32, barycentric))
}

#[cfg(test)]
mod tests {
    use std::{path::Path, time::Duration};

    use anyhow::{Context, Result};

    use crate::{Project, SceneRenderer};

    use super::*;

    const SIZE: Extent = Extent {
        width: 960,
        height: 600,
    };

    #[test]
    fn authored_workshop_picks_parented_mesh_and_cubes_across_view_changes() -> Result<()> {
        let project =
            Project::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase"))?;
        let index = project.scene_index(Some("entity-workshop"))?;
        let entities = project.scenes[index]
            .entities()
            .context("missing entities")?;
        let mut scene = SceneRenderer::new(&project, index)?;
        assert!(scene.authored_pick_frame(SIZE).is_none());
        let small = Extent {
            width: 412,
            height: 615,
        };
        for extent in [SIZE, small] {
            scene.frame_at_current_pose(&project, extent, Duration::ZERO)?;
            let frame = scene
                .authored_pick_frame(extent)
                .context("missing pick frame")?;
            for id in ["beacon", "left-marker", "right-marker"] {
                let pose = entities.world_transforms(id)?.context("missing pose")?;
                let pixel = frame
                    .view()
                    .project(pose.world.w_axis.truncate().to_array())
                    .context("pivot was clipped")?;
                assert_eq!(frame.pick(pixel), Some(id), "pixel {pixel:?} in {extent:?}");
                let hit = frame
                    .surface_hit(pixel)
                    .context("missing placement surface")?;
                let projected = frame.view().project(hit).context("clipped placement hit")?;
                assert!(DVec2::from_array(projected).distance(DVec2::from_array(pixel)) < 0.001);
            }
            assert_eq!(frame.pick([0.5, 0.5]), None);
            assert_eq!(frame.surface_hit([0.5, 0.5]), None);
            assert_eq!(frame.pick([f64::from(extent.width), 0.0]), None);
            assert_eq!(frame.pick([f64::NAN, 1.0]), None);
            let displayed = frame.view().clip_from_world();
            scene.toggle_projection();
            assert_eq!(
                scene
                    .authored_pick_frame(extent)
                    .context("missing displayed frame")?
                    .view()
                    .clip_from_world(),
                displayed
            );
        }
        assert!(scene.authored_pick_frame(SIZE).is_none());
        scene.invalidate_pick_frame();
        assert!(scene.authored_pick_frame(small).is_none());
        Ok(())
    }

    #[test]
    fn authored_picks_nearest_visible_and_keeps_first_at_equal_depth() -> Result<()> {
        let project = Project::read_manifest(
            br#"{
                "version":1,"title":"Picking","default_scene":"test",
                "scenes":[{"id":"test","title":"Test","background":[0,0,0],
                    "geometry":{"type":"entities","entities":[
                        {"id":"back","name":"Back","visual":{"type":"cube"}},
                        {"id":"first","name":"First","transform":{"translation":[0,0,1.5],
                         "scale":[0.4,0.4,0.4]},"visual":{"type":"cube"}},
                        {"id":"tie","name":"Tie","transform":{"translation":[0,0,1.5],
                         "scale":[0.4,0.4,0.4]},"visual":{"type":"cube"}},
                        {"id":"empty","name":"Empty","transform":{"translation":[0,0,3]}}
                    ]}
                }]
            }"#
            .as_slice(),
        )?;
        let mut scene = SceneRenderer::new(&project, 0)?;
        scene.frame_at_current_pose(&project, SIZE, Duration::ZERO)?;
        let frame = scene
            .authored_pick_frame(SIZE)
            .context("missing pick frame")?;
        assert_eq!(frame.pick([480.0, 300.0]), Some("first"));
        assert_eq!(frame.overlapping([480.0, 300.0]), ["first", "tie", "back"]);
        assert_eq!(frame.pick_if([480.0, 300.0], |id| id != "first"), None);
        assert_eq!(frame.pick([650.0, 300.0]), Some("back"));
        assert_eq!(frame.pick([900.0, 300.0]), None);
        assert!(frame.overlapping([900.0, 300.0]).is_empty());

        scene.frame_at_current_pose(&project, Extent::default(), Duration::ZERO)?;
        assert!(scene.authored_pick_frame(SIZE).is_none());
        scene.frame_at_current_pose(&project, SIZE, Duration::from_secs(1))?;
        assert!(
            scene
                .frame_at_current_pose(&project, SIZE, Duration::ZERO)
                .is_err()
        );
        assert!(scene.authored_pick_frame(SIZE).is_none());
        Ok(())
    }
}
