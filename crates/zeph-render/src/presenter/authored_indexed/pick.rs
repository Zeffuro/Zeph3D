use glam::{DVec3, Vec3};
use zeph_rhi::Extent;
use zeph_scene::EntityId;

use crate::{
    materials::View,
    picking::{cursor_ndc, depth_at, unproject},
};

use super::AuthoredIndexed;

impl AuthoredIndexed {
    pub(crate) fn visit_hits(
        &self,
        camera: View,
        extent: Extent,
        cursor: [f64; 2],
        mut hit: impl FnMut(EntityId, f32),
    ) -> Option<()> {
        let ndc = cursor_ndc(extent, cursor)?;
        let inverse = camera.clip.as_dmat4().inverse();
        let origin = unproject(inverse, ndc, 1.0)?;
        let direction = unproject(inverse, ndc, 0.5)? - origin;
        let mesh = self.draw_data().0;
        let indices = mesh.wide_indices()?;
        let mut vertex = mesh.material_vertex_reader()?;
        let eye = camera
            .eye
            .extend(if camera.orthographic { 0.0 } else { 1.0 })
            .to_array();
        let instances = self.resident_instances();
        for pick in self
            .picks
            .iter()
            .chain(self.prefab_picks())
            .chain(self.skinned_prefab_picks())
        {
            if !instances.slot_active(pick.slot)
                || !instances.camera_distance_visible(pick.slot, &eye)
            {
                continue;
            }
            let instance = instances.instance(pick.slot);
            let [x, y, z, half] = instance.center_half_size;
            let center = Vec3::new(x, y, z);
            if !hits_box(origin, direction, center.as_dvec3(), f64::from(half)) {
                continue;
            }
            let mut best = 0.0;
            let basis = instances.basis(pick.slot);
            for triangle in indices[pick.indices.clone()].as_chunks::<3>().0 {
                let points = triangle.map(|index| {
                    Vec3::from_array(
                        instance.world_position(vertex(index as usize).position, basis),
                    )
                });
                if vertex(triangle[0] as usize).surface[3] == 1.0 && !camera.front_face(points) {
                    continue;
                }
                if let Some(depth) =
                    depth_at(points.map(|point| camera.clip * point.extend(1.0)), ndc)
                    && depth > best
                {
                    best = depth;
                }
            }
            if best > 0.0 {
                hit(pick.entity, best);
            }
        }
        Some(())
    }
}

fn hits_box(origin: DVec3, direction: DVec3, center: DVec3, half: f64) -> bool {
    let mut entry = 0.0_f64;
    let mut exit = f64::INFINITY;
    let delta = (center - origin).to_array();
    for (delta, speed) in delta.into_iter().zip(direction.to_array()) {
        if speed == 0.0 {
            if delta.abs() > half {
                return false;
            }
        } else {
            let a = (delta - half) / speed;
            let b = (delta + half) / speed;
            entry = entry.max(a.min(b));
            exit = exit.min(a.max(b));
        }
    }
    entry <= exit
}
