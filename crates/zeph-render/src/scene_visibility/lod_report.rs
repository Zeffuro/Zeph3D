use serde::Serialize;
use zeph_rhi::{AlphaMode, VisibilityFrame};

use super::MeshBatch;

#[derive(Debug, Serialize)]
pub struct IndexedLodReport {
    pub visible_by_level: [usize; 4],
    pub camera_triangles: usize,
    pub full_detail_triangles: usize,
}

impl MeshBatch {
    pub(crate) fn lod_report(&self, frame: VisibilityFrame<'_>) -> Option<IndexedLodReport> {
        let mesh = frame.mesh()?;
        let view = frame.lod_view()?;
        let resident = frame.resident_instances()?;
        let ranges = &self.geometry.ranges;
        let instance_count = resident.len() as u32;
        let draw_count = ranges.len() as u32;
        let (instance_ends, draw_ends) = if resident.group_ends().is_empty() {
            (
                std::slice::from_ref(&instance_count),
                std::slice::from_ref(&draw_count),
            )
        } else {
            (resident.group_ends(), mesh.draw_group_ends())
        };
        let mut report = IndexedLodReport {
            visible_by_level: [0; 4],
            camera_triangles: 0,
            full_detail_triangles: 0,
        };
        let (mut instance_start, mut draw_start) = (0, 0);
        for (group, (&instance_end, &draw_end)) in instance_ends.iter().zip(draw_ends).enumerate() {
            let classifier = view.classifier_for_group(mesh, group);
            let mut visible = [0; 4];
            for instance in &frame.instances()[instance_start..instance_end as usize] {
                if frame.view.contains(instance) {
                    visible[classifier(instance)] += 1;
                }
            }
            let draws = &ranges[draw_start..draw_end as usize];
            let indices_at = |level| {
                if draws.is_empty() {
                    return mesh
                        .lod_index_range(level, 0, 0..mesh.indices().len() as u32)
                        .len();
                }
                draws
                    .iter()
                    .enumerate()
                    .map(|(offset, range)| {
                        let alpha = self.geometry.materials[range.kind.material()]
                            .definition
                            .alpha_mode;
                        if alpha == AlphaMode::Blend {
                            (range.end - range.start) as usize
                        } else {
                            mesh.lod_index_range(level, draw_start + offset, range.start..range.end)
                                .len()
                        }
                    })
                    .sum::<usize>()
            };
            for (level, count) in visible.into_iter().enumerate() {
                report.visible_by_level[level] += count;
                if count > 0 {
                    report.camera_triangles += count * indices_at(level) / 3;
                }
            }
            report.full_detail_triangles += visible.iter().sum::<usize>() * indices_at(0) / 3;
            instance_start = instance_end as usize;
            draw_start = draw_end as usize;
        }
        Some(report)
    }
}
