use std::collections::VecDeque;

use glam::Vec3;
use zeph_rhi::Vertex;
use zeph_scene::{EntityId, Runtime};

use crate::{components::MovementTrail, materials::View};

use super::{SurfaceKind, SurfaceRange};

mod geometry;

struct Trail {
    entity: EntityId,
    settings: MovementTrail,
    points: VecDeque<(Vec3, u64)>,
    last_sample: u64,
}

#[derive(Default)]
struct Trails {
    tick: u64,
    tracks: Vec<Trail>,
}

impl Trail {
    fn sample(&mut self, position: Option<Vec3>, tick: u64) {
        self.last_sample = tick;
        if !self.settings.enabled {
            self.points.clear();
            return;
        }
        let Some(position) = position.filter(|position| position.is_finite()) else {
            self.points.clear();
            return;
        };
        while self
            .points
            .front()
            .is_some_and(|&(_, birth)| tick - birth >= self.settings.lifetime_ticks)
        {
            self.points.pop_front();
        }
        if let Some(&(last, _)) = self.points.back() {
            let distance_squared = position.distance_squared(last);
            if distance_squared > self.settings.break_distance.powi(2) {
                self.points.clear();
            } else if distance_squared < self.settings.min_distance.powi(2) {
                return;
            }
        }
        if self.points.len() > self.settings.max_segments {
            self.points.pop_front();
        }
        self.points.push_back((position, tick));
    }

    fn faded_points(&self, tick: u64) -> impl ExactSizeIterator<Item = (Vec3, f32)> + '_ {
        let lifetime = self.settings.lifetime_ticks as f32;
        self.points
            .iter()
            .map(move |&(position, birth)| (position, 1.0 - (tick - birth) as f32 / lifetime))
    }
}

pub(super) fn install(runtime: &mut Runtime) {
    runtime.track_fixed_component_positions::<MovementTrail, Trails>(
        Trails::default(),
        |state, tick, positions| {
            state.tick = tick;
            for (entity, settings, position) in positions {
                let index = match state
                    .tracks
                    .binary_search_by_key(&entity, |trail| trail.entity)
                {
                    Ok(index) => index,
                    Err(index) => {
                        state.tracks.insert(
                            index,
                            Trail {
                                entity,
                                settings: *settings,
                                points: VecDeque::with_capacity(settings.max_segments + 1),
                                last_sample: tick,
                            },
                        );
                        index
                    }
                };
                let trail = &mut state.tracks[index];
                trail.settings = *settings;
                trail.sample(position, tick);
            }
            state.tracks.retain(|trail| trail.last_sample == tick);
        },
    );
}

pub(super) fn append(
    runtime: &Runtime,
    view: View,
    hdr: bool,
    (vertices, ranges, blend_order): (
        &mut Vec<Vertex>,
        &mut Vec<SurfaceRange>,
        &mut Vec<(usize, f32)>,
    ),
) -> bool {
    let Some(state) = runtime.fixed_pose_state::<Trails>() else {
        return false;
    };
    let start = ranges.len();
    for trail in &state.tracks {
        if trail.points.len() < 2 || runtime.extracted_transform(trail.entity).is_none() {
            continue;
        }
        geometry::append(
            trail.faded_points(state.tick),
            trail.settings.width,
            trail.settings.color,
            trail.settings.camera_facing,
            view,
            hdr,
            vertices,
            |range, depth| {
                blend_order.push((ranges.len(), depth));
                ranges.push(SurfaceRange {
                    start: range.start as u32,
                    end: range.end as u32,
                    kind: SurfaceKind::Trail,
                    separate_uvs: false,
                    indexed_solid: false,
                });
            },
        );
    }
    ranges.len() != start
}

#[cfg(test)]
mod tests;
