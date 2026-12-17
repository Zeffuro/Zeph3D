use glam::{DMat4, DVec2, DVec3, DVec4};
use zeph_rhi::{Extent, VisibilityFrame, VisibilityInstance};

use super::AuthoredIndexed;

const MAX_CANDIDATES: usize = 32;
const MAX_FACES: usize = 8;
const ROUNDING: f64 = 32.0 * f32::EPSILON as f64;

struct Projection {
    clip: DMat4,
    magnitude: DMat4,
    inset: f64,
}

struct Face {
    area: f64,
    far_depth: f64,
    edges: [DVec3; 4],
}

impl Projection {
    fn error(&self, center: DVec3, half: f64) -> DVec4 {
        self.magnitude * (center.abs() + DVec3::splat(half)).extend(1.0) * ROUNDING
    }

    fn face(&self, corners: [DVec3; 4], error: DVec4) -> Option<Face> {
        let mut points = [DVec2::ZERO; 4];
        let mut far_depth = 1.0_f64;
        let mut inset = 0.0_f64;
        for (point, world) in points.iter_mut().zip(corners) {
            let p = self.clip * world.extend(1.0);
            if !p.is_finite() || p.z <= error.z || p.z + error.z >= p.w - error.w {
                return None;
            }
            *point = p.truncate().truncate() / p.w;
            let uncertainty =
                (error.x.max(error.y) + point.abs().max_element() * error.w) / (p.w - error.w);
            inset = inset.max(uncertainty * 2.0 + self.inset);
            far_depth = far_depth.min((p.z - error.z) / (p.w + error.w));
        }
        let area = (points[2] - points[0]).perp_dot(points[3] - points[1]) * 0.5;
        if area.abs() < 0.01 {
            return None;
        }
        let mut edges = [DVec3::ZERO; 4];
        for (i, edge) in edges.iter_mut().enumerate() {
            let normal = (points[(i + 1) % 4] - points[i]).perp().try_normalize()? * area.signum();
            *edge = normal.extend(-normal.dot(points[i]) - inset);
            if normal.dot(points[(i + 2) % 4]) + edge.z <= 0.0
                || normal.dot(points[(i + 3) % 4]) + edge.z <= 0.0
            {
                return None;
            }
        }
        Some(Face {
            area: area.abs(),
            far_depth,
            edges,
        })
    }

    fn hidden(&self, pose: &VisibilityInstance, faces: &[Face]) -> bool {
        let [x, y, z, half] = pose.center_half_size.map(f64::from);
        let center = DVec3::new(x, y, z);
        let p = self.clip * center.extend(1.0);
        let radius = self.magnitude * DVec3::splat(half).extend(0.0) + self.error(center, half);
        let near_w = p.w - radius.w;
        if p.z <= radius.z || p.z + radius.z >= near_w {
            return false;
        }
        // Reverse Z. Test the whole box against each inset edge in homogeneous space.
        let nearest = (p.z + radius.z) / near_w;
        let xyw = DVec3::new(p.x, p.y, p.w);
        let reach = DVec3::new(radius.x, radius.y, radius.w);
        faces.iter().any(|face| {
            nearest + 1e-6 < face.far_depth
                && face
                    .edges
                    .iter()
                    .all(|edge| edge.dot(xyw) > edge.abs().dot(reach))
        })
    }
}

impl AuthoredIndexed {
    pub(in crate::presenter) fn occlude(
        &self,
        frame: VisibilityFrame<'_>,
        extent: Extent,
        hidden: &mut Vec<bool>,
    ) {
        zeph_profile::scope!("Indexed camera occlusion");
        hidden.clear();
        if !extent.has_area() {
            return;
        }
        let mesh = self.draw_data().0;
        let (Some(indices), Some(mut vertex)) =
            (mesh.wide_indices(), mesh.material_vertex_reader())
        else {
            return;
        };
        let residents = self.resident_instances();
        let columns = frame
            .view
            .clip_from_world()
            .map(|column| column.map(f64::from));
        let projection = Projection {
            clip: DMat4::from_cols_array_2d(&columns),
            magnitude: DMat4::from_cols_array_2d(&columns.map(|column| column.map(f64::abs))),
            inset: 4.0 / f64::from(extent.width.min(extent.height)),
        };
        let mut candidates = Vec::with_capacity(MAX_CANDIDATES + 1);
        for pick in self
            .picks
            .iter()
            .filter(|pick| pick.cube && frame.camera_contains(pick.slot))
        {
            let [x, y, z, half] = frame.instance(pick.slot).center_half_size.map(f64::from);
            let center = DVec3::new(x, y, z);
            let depth = (projection.clip * center.extend(1.0)).w;
            if depth <= 0.0 {
                continue;
            }
            let size = half / depth;
            let rank = candidates.partition_point(|&(previous, _)| previous >= size);
            if rank < MAX_CANDIDATES {
                candidates.insert(rank, (size, pick));
                candidates.truncate(MAX_CANDIDATES);
            }
        }
        let mut faces = Vec::with_capacity(MAX_FACES + 1);
        for (_, pick) in candidates {
            let pose = frame.instance(pick.slot);
            let basis = residents.basis(pick.slot);
            let [x, y, z, half] = pose.center_half_size.map(f64::from);
            let error = projection.error(DVec3::new(x, y, z), half);
            for quad in indices[pick.indices.clone()].as_chunks::<6>().0 {
                // append_cube emits two triangles with a shared diagonal, in either winding.
                let order = if quad[1] == quad[5] {
                    [0, 2, 1, 4]
                } else {
                    [0, 1, 2, 5]
                };
                let corners = order.map(|index| {
                    let index = quad[index];
                    let position = vertex(index as usize).position;
                    DVec3::from_array(pose.world_position(position, basis).map(f64::from))
                });
                if let Some(face) = projection.face(corners, error) {
                    let rank = faces.partition_point(|previous: &Face| previous.area >= face.area);
                    if rank < MAX_FACES {
                        faces.insert(rank, face);
                        faces.truncate(MAX_FACES);
                    }
                }
            }
        }
        if faces.is_empty() {
            return;
        }
        hidden.extend(
            residents
                .iter()
                .enumerate()
                .map(|(slot, pose)| frame.camera_contains(slot) && projection.hidden(pose, &faces)),
        );
        if !hidden.contains(&true) {
            hidden.clear();
        }
    }
}

#[cfg(test)]
mod tests;
