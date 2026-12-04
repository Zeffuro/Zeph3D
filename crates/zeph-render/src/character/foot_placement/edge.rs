use anyhow::Result;
use glam::{Mat4, Quat, Vec3};
use zeph_asset::SkinPose;
use zeph_physics::{BoxFace3d, MotorConfig3d, PhysicsWorld3d, RayHit3d};

use super::{
    FootEdgeSnapshot, FootPlacement, FootPlacementPose, Leg, PlantedLeg, ground_at, knee_bend,
};
use crate::skinned::SkinSample;

const FACE_HEIGHT_TOLERANCE: f32 = 0.006;
const CLEARANCE_MARGIN: f32 = 0.0015;
const SOLVED_TOLERANCE: f32 = 0.003;
const MAX_HOVER: f32 = 0.015;

pub(super) struct GroundQuery<'a> {
    pub world: &'a PhysicsWorld3d,
    pub config: MotorConfig3d,
    pub feet_y: f32,
    pub limit: f32,
    pub model: Mat4,
    pub inverse: Mat4,
    pub up_scale: f32,
    pub dt: f32,
    pub recontact: bool,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct EdgeMotion {
    y: f32,
    rotation: Quat,
}

impl Default for EdgeMotion {
    fn default() -> Self {
        Self {
            y: 0.0,
            rotation: Quat::IDENTITY,
        }
    }
}

impl EdgeMotion {
    fn approach(self, desired: Self, length: f32, dt: f32, recontact: bool) -> Self {
        let rise = if recontact { 11.0 } else { 5.5 } * length * dt;
        let fall = 4.5 * length * dt;
        let y = desired.y.clamp((self.y - fall).max(0.0), self.y + rise);
        let angle = 2.0 * self.rotation.dot(desired.rotation).abs().min(1.0).acos();
        let turn = 720.0_f32.to_radians() * dt;
        let rotation = if angle > turn {
            self.rotation.slerp(desired.rotation, turn / angle)
        } else {
            desired.rotation
        };
        Self { y, rotation }
    }

    fn active(self) -> bool {
        self.y > 0.0001 || self.rotation.dot(Quat::IDENTITY).abs() < 0.999999
    }

    fn placement(self, leg: &Leg, ankle: Vec3, bend: Vec3, inverse: Mat4) -> PlantedLeg {
        PlantedLeg {
            chain: leg.chain.map(|joint| joint as u16),
            target: ankle + inverse.transform_vector3(Vec3::Y * self.y),
            knee_hint: bend,
            up: self.rotation * Vec3::Y,
            weight: 1.0,
        }
    }
}

#[derive(Clone, Copy)]
struct Witness {
    local: Vec3,
    penetration: f32,
    hit: RayHit3d,
}

#[derive(Clone, Copy)]
struct Edge {
    index: usize,
    face: Option<BoxFace3d>,
    witness: Witness,
}

#[derive(Clone, Copy)]
struct Lift {
    y: f32,
    angle: f32,
    rotation: Quat,
}

impl GroundQuery<'_> {
    fn footprint(&self, leg: &Leg, pose: &SkinPose) -> [Option<Witness>; 4] {
        let mut ends = leg.sole.ends();
        std::array::from_fn(|_| {
            let local = leg.sole.point(pose, ends.next()?);
            let world = self.model.transform_point3(local);
            let hit = ground_at(self.world, self.config, self.feet_y, self.limit, world)?;
            Some(Witness {
                local,
                penetration: hit.position.y - world.y,
                hit,
            })
        })
    }

    fn deepest_on_face(
        &self,
        points: impl Iterator<Item = Vec3>,
        face: BoxFace3d,
        hit: RayHit3d,
    ) -> Option<Witness> {
        points
            .filter_map(|local| {
                let point = self.model.transform_point3(local);
                let projected = face.project_vertical(point)?;
                if projected.y < self.feet_y - self.limit - 0.00001
                    || projected.y > self.feet_y + self.limit + 0.02001
                {
                    return None;
                }
                Some(Witness {
                    local,
                    penetration: projected.y - point.y,
                    hit: RayHit3d {
                        position: projected,
                        ..hit
                    },
                })
            })
            .max_by(|first, second| first.penetration.total_cmp(&second.penetration))
    }

    fn required_lift(
        &self,
        ankle: Vec3,
        witnesses: &[Option<Witness>; 4],
        edge: Edge,
        points: &[Vec3],
        rotation: Quat,
    ) -> f32 {
        let rotate = |point| ankle + rotation * (point - ankle);
        let representative = witnesses
            .iter()
            .flatten()
            .map(|witness| {
                let point = self.model.transform_point3(rotate(witness.local));
                witness.hit.normal.dot(witness.hit.position - point) / witness.hit.normal.y
                    + CLEARANCE_MARGIN
            })
            .fold(0.0, f32::max);
        let finite = edge
            .face
            .and_then(|face| {
                self.deepest_on_face(points.iter().copied().map(rotate), face, edge.witness.hit)
            })
            .map_or(0.0, |witness| witness.penetration + CLEARANCE_MARGIN);
        representative.max(finite)
    }

    fn lift_options(
        &self,
        ankle: Vec3,
        leg_length: f32,
        witnesses: &[Option<Witness>; 4],
        edge: Edge,
        points: &[Vec3],
    ) -> [Lift; 2] {
        let limit = self.limit.min(leg_length * 0.4);
        let vertical = Lift {
            y: self
                .required_lift(ankle, witnesses, edge, points, Quat::IDENTITY)
                .min(limit),
            angle: 0.0,
            rotation: Quat::IDENTITY,
        };
        let mut preferred = vertical;
        let direction = (edge.witness.local - ankle).with_y(0.0).normalize_or_zero();
        if direction != Vec3::ZERO {
            let axis = direction.cross(Vec3::Y);
            for degrees in [5.0_f32, 10.0, 15.0, 20.0] {
                let angle = degrees.to_radians();
                let rotation = Quat::from_axis_angle(axis, angle);
                let y = self.required_lift(ankle, witnesses, edge, points, rotation);
                let cost = y + angle * leg_length * 0.27;
                let best = preferred.y + preferred.angle * leg_length * 0.27;
                if y <= limit && cost < best {
                    preferred = Lift { y, angle, rotation };
                }
            }
        }
        [preferred, vertical]
    }

    fn edge(
        &self,
        witnesses: &[Option<Witness>; 4],
        primary: Option<RayHit3d>,
        points: &[Vec3],
    ) -> Option<Edge> {
        witnesses
            .iter()
            .copied()
            .enumerate()
            .filter_map(|(index, witness)| {
                let witness = witness?;
                if !above_primary(witness.hit, primary) {
                    return None;
                }
                let face = self.world.box_face_at_hit(witness.hit);
                let witness = if let Some(face) = face {
                    self.deepest_on_face(points.iter().copied(), face, witness.hit)?
                } else {
                    witness
                };
                Some(Edge {
                    index,
                    face,
                    witness,
                })
            })
            .max_by(|first, second| {
                first
                    .witness
                    .penetration
                    .total_cmp(&second.witness.penetration)
            })
    }

    fn solved_edge(
        &self,
        leg: &Leg,
        pose: &SkinPose,
        solved: &[Option<Witness>; 4],
        edge: Edge,
    ) -> Option<Witness> {
        if let Some(face) = edge.face {
            self.deepest_on_face(leg.sole.points(pose), face, edge.witness.hit)
        } else {
            solved[edge.index].filter(|solved| solved.hit.shape == edge.witness.hit.shape)
        }
    }
}

impl FootPlacement {
    pub(super) fn resolve_edges(
        &mut self,
        sample: SkinSample,
        correction: &mut FootPlacementPose,
        primary: [Option<RayHit3d>; 2],
        query: GroundQuery<'_>,
    ) -> Result<[Option<FootEdgeSnapshot>; 2]> {
        let mut active = [None; 2];
        for index in 0..2 {
            let leg = &self.legs[index];
            let previous = self.edge_motion[index];
            self.edge_motion[index] = EdgeMotion::default();
            let witnesses = query.footprint(leg, &self.pose);
            if witnesses.iter().all(Option::is_none) {
                continue;
            }
            // Only a raised support needs every sampled point checked against its finite face.
            let (edge, points) = if witnesses
                .iter()
                .flatten()
                .any(|witness| above_primary(witness.hit, primary[index]))
            {
                let points: Vec<_> = leg.sole.points(&self.pose).collect();
                (query.edge(&witnesses, primary[index], &points), points)
            } else {
                (None, Vec::new())
            };
            let needs_correction = edge.filter(|edge| edge.witness.penetration > CLEARANCE_MARGIN);
            if needs_correction.is_none() && !previous.active() {
                continue;
            }
            let [hip, knee, ankle] = leg.chain.map(|joint| self.pose.joint_position(joint));
            let (Some(hip), Some(knee), Some(ankle)) = (hip, knee, ankle) else {
                anyhow::bail!("missing sampled leg joints for tread placement");
            };
            let mut bend = knee_bend(hip, knee, ankle);
            if bend.length_squared() <= (leg.length * 0.015).powi(2) {
                bend = leg.rest_bend;
            }
            let length = leg.length * query.up_scale;
            let other = &self.legs[1 - index];
            let coupled = self.cross_weighted_sole[index].then(|| {
                let sampled = query.footprint(other, &self.pose);
                let raised = active[1 - index].or_else(|| {
                    let primary = primary[1 - index];
                    if !sampled
                        .iter()
                        .flatten()
                        .any(|witness| above_primary(witness.hit, primary))
                    {
                        return None;
                    }
                    let points: Vec<_> = other.sole.points(&self.pose).collect();
                    query.edge(&sampled, primary, &points)
                });
                let raised = raised.map(|edge| {
                    let before = query.solved_edge(other, &self.pose, &sampled, edge);
                    (edge, before)
                });
                (sampled, raised)
            });
            let keeps_other_support = |pose: &SkinPose| {
                coupled.as_ref().is_none_or(|(before, raised)| {
                    let after = query.footprint(other, pose);
                    preserves_support(before, &after)
                        && raised.is_none_or(|(edge, prior)| {
                            preserves_clearance(prior, query.solved_edge(other, pose, &after, edge))
                        })
                })
            };
            let mut best: Option<(PlantedLeg, EdgeMotion, f32)> = None;
            if let Some(edge) = needs_correction {
                let [preferred, vertical] =
                    query.lift_options(ankle, length, &witnesses, edge, &points);
                let limit = query.limit.min(length * 0.4);
                let mut lift = preferred;
                let mut last_motion = None;
                for attempt in 0..3 {
                    let motion = previous.approach(
                        EdgeMotion {
                            y: lift.y,
                            rotation: lift.rotation,
                        },
                        length,
                        query.dt,
                        query.recontact,
                    );
                    if !motion.active() {
                        break;
                    }
                    if last_motion == Some(motion) {
                        lift = vertical;
                        continue;
                    }
                    last_motion = Some(motion);
                    let candidate = motion.placement(leg, ankle, bend, query.inverse);
                    candidate.apply(&self.skin, &mut self.pose)?;
                    let solved = query.footprint(leg, &self.pose);
                    let hit = query.solved_edge(leg, &self.pose, &solved, edge);
                    let preserved =
                        preserves_support(&witnesses, &solved) && keeps_other_support(&self.pose);
                    let cleared = hit.is_none()
                        && edge.face.is_some()
                        && lift.angle != 0.0
                        && solved.iter().flatten().any(|witness| {
                            primary[index].is_some_and(|hit| witness.hit.shape == hit.shape)
                        });
                    let penetration = hit.map_or(-SOLVED_TOLERANCE, |hit| hit.penetration);
                    if preserved
                        && (cleared
                            || hit.is_some()
                                && penetration + 0.0005 < edge.witness.penetration
                                && penetration >= -MAX_HOVER)
                        && best
                            .as_ref()
                            .is_none_or(|&(_, _, last)| penetration.abs() < last)
                    {
                        best = Some((candidate, motion, penetration.abs()));
                    }
                    sample.sample_pose(&self.skin, &mut self.pose)?;
                    correction.apply(&self.skin, &mut self.pose)?;
                    if best.is_some_and(|(_, _, last)| last <= SOLVED_TOLERANCE) {
                        break;
                    }
                    lift = if attempt == 0 && preferred.angle != 0.0 {
                        vertical
                    } else {
                        let residual = hit.map_or(0.0, |witness| witness.penetration.max(0.0));
                        let y = (lift.y + residual * 1.3).min(limit);
                        if y <= lift.y + CLEARANCE_MARGIN || motion.y < lift.y - CLEARANCE_MARGIN {
                            break;
                        }
                        Lift { y, ..vertical }
                    };
                }
            }
            if let Some((candidate, motion, _)) = best {
                candidate.apply(&self.skin, &mut self.pose)?;
                correction.edges[index] = Some(candidate);
                self.edge_motion[index] = motion;
                active[index] = edge;
            } else {
                let motion = previous.approach(EdgeMotion::default(), length, query.dt, false);
                if motion.active() {
                    let candidate = motion.placement(leg, ankle, bend, query.inverse);
                    candidate.apply(&self.skin, &mut self.pose)?;
                    let solved = query.footprint(leg, &self.pose);
                    let keeps_edge = edge.is_none_or(|edge| {
                        preserves_clearance(
                            Some(edge.witness),
                            query.solved_edge(leg, &self.pose, &solved, edge),
                        )
                    });
                    if preserves_support(&witnesses, &solved)
                        && keeps_other_support(&self.pose)
                        && keeps_edge
                    {
                        correction.edges[index] = Some(candidate);
                        self.edge_motion[index] = motion;
                        active[index] = edge;
                    } else {
                        sample.sample_pose(&self.skin, &mut self.pose)?;
                        correction.apply(&self.skin, &mut self.pose)?;
                    }
                }
            }
        }
        Ok(std::array::from_fn(|index| {
            let edge = active[index]?;
            let leg = &self.legs[index];
            let solved = if edge.face.is_some() {
                [None; 4]
            } else {
                query.footprint(leg, &self.pose)
            };
            let hit = query.solved_edge(leg, &self.pose, &solved, edge);
            let surface = hit.map_or(edge.witness.hit, |witness| witness.hit);
            Some(FootEdgeSnapshot {
                point: surface.position.to_array(),
                normal: surface.normal.to_array(),
                clearance: hit.map(|witness| -witness.penetration * surface.normal.y),
                lift: self.edge_motion[index].y,
            })
        }))
    }
}

fn above_primary(hit: RayHit3d, primary: Option<RayHit3d>) -> bool {
    primary.is_none_or(|primary| {
        primary.normal.dot(hit.position - primary.position)
            > FACE_HEIGHT_TOLERANCE * primary.normal.y
    })
}

fn preserves_support(before: &[Option<Witness>; 4], after: &[Option<Witness>; 4]) -> bool {
    before
        .iter()
        .zip(after)
        .all(|(&before, &after)| preserves_clearance(before, after))
}

fn preserves_clearance(before: Option<Witness>, after: Option<Witness>) -> bool {
    after.is_none_or(|result| {
        result.penetration
            <= before.map_or(0.0, |witness| witness.penetration.max(0.0)) + SOLVED_TOLERANCE
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use zeph_physics::{BodyDesc3d, CollisionLayers, Shape3d};

    #[test]
    fn a_boot_moved_off_a_face_cannot_reenter_with_penetration() -> Result<()> {
        let mut world = PhysicsWorld3d::new(Vec3::ZERO, 1.0 / 60.0)?;
        let body = world.insert_body(BodyDesc3d::default())?;
        world.insert_shape(
            body,
            Shape3d::Box {
                half_extents: Vec3::ONE,
            },
            CollisionLayers::default(),
        )?;
        let hit = world
            .raycast_solids(Vec3::Y * 2.0, Vec3::NEG_Y, 2.0, u32::MAX)?
            .expect("probe the top of the test box");
        let witness = Witness {
            local: Vec3::ZERO,
            penetration: 0.006,
            hit,
        };
        assert!(!preserves_clearance(None, Some(witness)));
        assert!(preserves_clearance(Some(witness), None));
        Ok(())
    }

    #[test]
    fn tread_correction_bounds_the_lift_and_release_between_fixed_steps() {
        let neutral = EdgeMotion::default();
        let raised = EdgeMotion {
            y: 0.12,
            rotation: Quat::from_rotation_x(20.0_f32.to_radians()),
        };
        let tick = 1.0 / 60.0;
        let approach = neutral.approach(raised, 0.4, tick, false);
        let recontact = neutral.approach(raised, 0.4, tick, true);
        assert!(approach.y < 0.04 && recontact.y > 0.07);
        assert!(approach.rotation.angle_between(Quat::IDENTITY).to_degrees() < 12.01);
        let release = approach.approach(neutral, 0.4, tick, false);
        assert!(release.y > 0.0 && release.y < approach.y);
        assert!(!release.approach(neutral, 0.4, tick, false).active());
    }
}
