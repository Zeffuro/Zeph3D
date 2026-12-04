use std::sync::Arc;

use anyhow::{Context, Result, ensure};
use glam::{Quat, Vec3};
use serde::{Deserialize, Serialize};
use zeph_asset::{SkinAsset, SkinPose};
use zeph_physics::{BodyHandle, MotorConfig3d, MotorState3d, PhysicsWorld3d, RayHit3d};
use zeph_scene::{EntityId, Runtime};

use crate::skinned::SkinSample;

mod edge;
mod sole;

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(untagged)]
pub enum FootPlacementJoint {
    Name(String),
    Index(u16),
}

impl FootPlacementJoint {
    pub fn at(skin: &SkinAsset, index: u16) -> Self {
        let Some(name) = skin.joint_name(usize::from(index)) else {
            return Self::Index(index);
        };
        if (0..skin.joints().len())
            .filter(|&i| skin.joint_name(i) == Some(name))
            .count()
            == 1
        {
            Self::Name(name.into())
        } else {
            Self::Index(index)
        }
    }

    pub fn resolve(&self, skin: &SkinAsset) -> Option<usize> {
        match self {
            Self::Index(index) => {
                let index = usize::from(*index);
                skin.joints().get(index).map(|_| index)
            }
            Self::Name(name) => {
                let mut matches =
                    (0..skin.joints().len()).filter(|&i| skin.joint_name(i) == Some(name));
                let index = matches.next()?;
                matches.next().is_none().then_some(index)
            }
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct FootPlacementSettings {
    pub pelvis: FootPlacementJoint,
    pub left_ankle: FootPlacementJoint,
    pub right_ankle: FootPlacementJoint,
}

impl FootPlacementSettings {
    pub fn validate(&self, skin: &SkinAsset) -> Result<()> {
        self.chains(skin).map(|_| ())
    }

    fn chains(&self, skin: &SkinAsset) -> Result<(usize, [[usize; 3]; 2])> {
        let pelvis = self
            .pelvis
            .resolve(skin)
            .context("missing or ambiguous pelvis joint")?;
        let leg = |ankle: &FootPlacementJoint| -> Result<[usize; 3]> {
            let ankle = ankle
                .resolve(skin)
                .context("missing or ambiguous ankle joint")?;
            let knee = parent(skin, ankle).context("the ankle needs a knee parent")?;
            let hip = parent(skin, knee).context("the knee needs a hip parent")?;
            ensure!(
                hip != pelvis && in_branch(skin, hip, pelvis),
                "the pelvis must be an ancestor of the hip"
            );
            for [upper, lower] in [[hip, knee], [knee, ankle]] {
                let upper = skin
                    .rest_joint_position(upper)
                    .context("missing leg joint")?;
                let lower = skin
                    .rest_joint_position(lower)
                    .context("missing leg joint")?;
                let length = upper.distance(lower);
                ensure!(
                    length.is_finite() && length > f32::EPSILON,
                    "leg joints must be separated in the rest pose"
                );
            }
            Ok([hip, knee, ankle])
        };
        let left = leg(&self.left_ankle).context("left leg")?;
        let right = leg(&self.right_ankle).context("right leg")?;
        ensure!(
            !in_branch(skin, left[0], right[0]) && !in_branch(skin, right[0], left[0]),
            "the two ankles must belong to separate legs"
        );
        Ok((pelvis, [left, right]))
    }
}

fn parent(skin: &SkinAsset, joint: usize) -> Option<usize> {
    skin.joints().get(joint)?.parent.map(usize::from)
}

fn in_branch(skin: &SkinAsset, joint: usize, root: usize) -> bool {
    std::iter::successors(Some(joint), |&joint| parent(skin, joint)).any(|joint| joint == root)
}

#[derive(Clone, Copy)]
pub(crate) struct FootPlacementPose {
    pub tick: u64,
    pelvis: u16,
    offset: Vec3,
    legs: [Option<PlantedLeg>; 2],
    edges: [Option<PlantedLeg>; 2],
}

impl FootPlacementPose {
    pub(crate) fn apply(self, skin: &SkinAsset, pose: &mut SkinPose) -> Result<()> {
        if self.offset != Vec3::ZERO {
            skin.translate_pose_joint(pose, usize::from(self.pelvis), self.offset)?;
        }
        for leg in self.legs.into_iter().chain(self.edges).flatten() {
            leg.apply(skin, pose)?;
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
struct PlantedLeg {
    chain: [u16; 3],
    target: Vec3,
    knee_hint: Vec3,
    up: Vec3,
    weight: f32,
}

impl PlantedLeg {
    fn apply(self, skin: &SkinAsset, pose: &mut SkinPose) -> Result<()> {
        skin.apply_leg_ik(
            pose,
            self.chain.map(usize::from),
            self.target,
            self.knee_hint,
            self.up,
            self.weight,
        )
    }
}

struct Leg {
    chain: [usize; 3],
    rest_height: f32,
    sole: sole::FootSole,
    length: f32,
    rest_bend: Vec3,
}

impl Leg {
    fn new(skin: &SkinAsset, chain: [usize; 3]) -> Result<Self> {
        let [hip, knee, ankle] = chain.map(|joint| skin.rest_joint_position(joint));
        let (Some(hip), Some(knee), Some(ankle)) = (hip, knee, ankle) else {
            anyhow::bail!("missing foot placement rest transforms");
        };
        let length = hip.distance(knee) + knee.distance(ankle);
        ensure!(
            length.is_finite() && length > f32::EPSILON,
            "foot placement needs a nonzero leg length"
        );
        Ok(Self {
            chain,
            rest_height: ankle.y,
            sole: sole::FootSole::new(skin, chain[2], ankle, length),
            length,
            rest_bend: knee_bend(hip, knee, ankle),
        })
    }
}

fn knee_bend(hip: Vec3, knee: Vec3, ankle: Vec3) -> Vec3 {
    let axis = (ankle - hip).normalize_or_zero();
    let upper = knee - hip;
    upper - axis * upper.dot(axis)
}

#[derive(Clone, Copy)]
struct Anchor {
    body: BodyHandle,
    local: Vec3,
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct FootContactSnapshot {
    pub point: [f32; 3],
    pub normal: [f32; 3],
    pub ankle: [f32; 3],
    pub weight: f32,
    pub clearance: f32,
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct FootEdgeSnapshot {
    pub point: [f32; 3],
    pub normal: [f32; 3],
    pub clearance: Option<f32>,
    pub lift: f32,
}

#[derive(Debug, Default, Serialize)]
pub struct FootPlacementSnapshot {
    pub pelvis_offset: f32,
    pub left: Option<FootContactSnapshot>,
    pub right: Option<FootContactSnapshot>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub left_edge: Option<FootEdgeSnapshot>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub right_edge: Option<FootEdgeSnapshot>,
}

pub(super) enum FootPlacementPlayback {
    Locomotion,
    Machine { pending: bool },
}

pub(super) struct FootPlacement {
    pub(super) entity: String,
    pub(super) playback: FootPlacementPlayback,
    visual: EntityId,
    skin: Arc<SkinAsset>,
    pose: SkinPose,
    pelvis: usize,
    legs: [Leg; 2],
    anchors: [Option<Anchor>; 2],
    weights: [f32; 2],
    pelvis_offset: f32,
    edge_motion: [edge::EdgeMotion; 2],
    edge_grounded: bool,
    cross_weighted_sole: [bool; 2],
    pub(super) correction: Option<FootPlacementPose>,
    pub(super) snapshot: FootPlacementSnapshot,
}

impl FootPlacement {
    pub(super) fn new(
        (entity, visual): (&str, EntityId),
        playback: FootPlacementPlayback,
        skin: Arc<SkinAsset>,
        settings: &FootPlacementSettings,
    ) -> Result<Self> {
        let (pelvis, [left, right]) = settings.chains(&skin)?;
        let legs = [Leg::new(&skin, left)?, Leg::new(&skin, right)?];
        let cross_weighted_sole = [
            legs[1].sole.uses_branch(&skin, left[0]),
            legs[0].sole.uses_branch(&skin, right[0]),
        ];
        Ok(Self {
            entity: entity.to_owned(),
            playback,
            visual,
            pose: SkinPose::with_capacity(skin.joints().len()),
            legs,
            skin,
            pelvis,
            anchors: [None; 2],
            weights: [0.; 2],
            pelvis_offset: 0.,
            edge_motion: [edge::EdgeMotion::default(); 2],
            edge_grounded: false,
            cross_weighted_sole,
            correction: None,
            snapshot: FootPlacementSnapshot::default(),
        })
    }

    pub(super) fn reset(&mut self) {
        if let FootPlacementPlayback::Machine { pending } = &mut self.playback {
            *pending = false;
        }
        self.anchors = [None; 2];
        self.weights = [0.; 2];
        self.pelvis_offset = 0.;
        self.edge_motion = [edge::EdgeMotion::default(); 2];
        self.edge_grounded = false;
        self.correction = None;
        self.snapshot = FootPlacementSnapshot::default();
    }

    pub(super) fn step(
        &mut self,
        sample: SkinSample,
        runtime: &Runtime,
        world: &PhysicsWorld3d,
        motor: (MotorState3d, MotorConfig3d, Vec3),
        time: (u64, f32),
    ) -> Result<()> {
        let (state, config, facing) = motor;
        let (tick, dt) = time;
        let Some(model) = runtime.fixed_visual_transform(self.visual) else {
            self.reset();
            return Ok(());
        };
        let inverse = model.inverse();
        let up_scale = model.y_axis.truncate().length();
        if !inverse.is_finite() || !up_scale.is_finite() || up_scale <= 0.0 {
            self.reset();
            return Ok(());
        }
        sample.sample_pose(&self.skin, &mut self.pose)?;
        let mut legs = [None; 2];
        let mut contacts = [None; 2];
        let mut down: f32 = 0.0;
        let leg_scale =
            ((self.legs[0].length + self.legs[1].length) * up_scale / 1.65).clamp(0.3, 3.0);
        let forward = inverse.transform_vector3(facing).normalize_or_zero();
        let limit = (config.step_height + 0.12).clamp(0.16, 0.60);
        let sample_ground = |foot| ground_at(world, config, state.feet.y, limit, foot);
        let response = (dt * 16.0).min(1.0);
        let air_weight = if let SkinSample::Locomotion(pose, _) = sample {
            (1.0 - pose.jump.map_or(0., |clip| clip.weight)
                - pose.fall.map_or(0., |clip| clip.weight))
            .max(0.0)
        } else {
            1.0
        };
        if air_weight < 0.01 {
            self.reset();
            return Ok(());
        }
        let recontact = !self.edge_grounded;
        self.edge_grounded = true;
        for (index, leg) in self.legs.iter().enumerate() {
            let ankle = self
                .pose
                .joint_position(leg.chain[2])
                .context("missing sampled ankle")?;
            let foot = model.transform_point3(ankle);
            let elevation = (ankle.y - leg.rest_height) / leg.length;
            let want = if self.anchors[index].is_some() {
                0.115
            } else {
                0.070
            };
            let target_weight = (1.0 - ((elevation - 0.020) / 0.10).clamp(0., 1.)) * air_weight;
            self.weights[index] += (target_weight - self.weights[index]) * response;
            let predicted = self.anchors[index].and_then(|anchor| {
                let body = world.body_state(anchor.body)?;
                let point = body.position + body.rotation * anchor.local;
                let lateral = (point - foot).with_y(0.).length();
                (elevation < want && lateral <= leg.length * up_scale * 0.18)
                    .then_some((anchor.body, point))
            });
            let planted = predicted
                .and_then(|(body, point)| sample_ground(point).filter(|hit| hit.body == body));
            let hit = planted.or_else(|| sample_ground(foot));
            let Some(hit) = hit else {
                self.anchors[index] = None;
                self.weights[index] = 0.0;
                continue;
            };
            self.anchors[index] = if planted.is_some() || elevation < 0.048 {
                world.body_state(hit.body).map(|body| Anchor {
                    body: hit.body,
                    local: body.rotation.conjugate() * (hit.position - body.position),
                })
            } else {
                None
            };
            let weight = self.weights[index];
            let plane = model.transpose().transform_vector3(hit.normal);
            let up = plane.normalize_or_zero();
            let tilt = Quat::from_rotation_arc(Vec3::Y, up);
            let [floor, tilted] =
                leg.sole
                    .lowest_projections(&self.pose, ankle, [plane, tilt.inverse() * plane]);
            let anchor_height = hit.normal.dot(foot - hit.position);
            let clearance = (anchor_height + floor) / hit.normal.y;
            let ankle_height = (-tilted / hit.normal.y).clamp(0.0, leg.length * up_scale);
            let target = hit.position + Vec3::Y * ankle_height;
            down = down.min(-clearance * weight);
            let hip = self
                .pose
                .joint_position(leg.chain[0])
                .context("missing sampled hip")?;
            let knee = self
                .pose
                .joint_position(leg.chain[1])
                .context("missing sampled knee")?;
            let bend = knee_bend(hip, knee, ankle);
            let threshold = (leg.length * 0.015).powi(2);
            let knee_hint = if bend.length_squared() > threshold {
                bend
            } else if leg.rest_bend.length_squared() > threshold {
                leg.rest_bend
            } else {
                forward
            };
            legs[index] = Some(PlantedLeg {
                chain: leg.chain.map(|joint| joint as u16),
                target: inverse.transform_point3(target),
                knee_hint,
                up,
                weight,
            });
            contacts[index] = Some((hit, clearance));
        }
        self.pelvis_offset += (down.max(-0.12 * leg_scale) - self.pelvis_offset) * response;
        for (target, contact) in legs.iter_mut().zip(contacts) {
            if let Some((leg, (_, clearance))) = target.as_mut().zip(contact) {
                let penetration = -clearance - self.pelvis_offset;
                let support = ((penetration / leg_scale - 0.01) / 0.04).clamp(0.0, 1.0);
                leg.weight = leg.weight.max(support * air_weight);
                if leg.weight < 0.01 {
                    *target = None;
                }
            }
        }
        let mut correction = FootPlacementPose {
            tick,
            pelvis: self.pelvis as u16,
            offset: inverse.transform_vector3(Vec3::Y * self.pelvis_offset),
            legs,
            edges: [None; 2],
        };
        correction.apply(&self.skin, &mut self.pose)?;
        let [left_edge, right_edge] = self.resolve_edges(
            sample,
            &mut correction,
            contacts.map(|contact| contact.map(|(hit, _)| hit)),
            edge::GroundQuery {
                world,
                config,
                feet_y: state.feet.y,
                limit,
                model,
                inverse,
                up_scale,
                dt,
                recontact,
            },
        )?;
        if correction
            .legs
            .iter()
            .chain(&correction.edges)
            .all(Option::is_none)
            && self.pelvis_offset.abs() < 0.001
        {
            self.reset();
            self.edge_grounded = true;
            return Ok(());
        }
        let [left, right] = std::array::from_fn(|index| {
            let (hit, _) = contacts[index]?;
            let weight = correction.legs[index]?.weight;
            let leg = &self.legs[index];
            let local = self.pose.joint_position(leg.chain[2])?;
            let ankle = model.transform_point3(local);
            let plane = model.transpose().transform_vector3(hit.normal);
            let [sole] = leg.sole.lowest_projections(&self.pose, local, [plane]);
            Some(FootContactSnapshot {
                point: hit.position.to_array(),
                normal: hit.normal.to_array(),
                ankle: ankle.to_array(),
                weight,
                clearance: hit.normal.dot(ankle - hit.position) + sole,
            })
        });
        self.correction = Some(correction);
        self.snapshot = FootPlacementSnapshot {
            pelvis_offset: self.pelvis_offset,
            left,
            right,
            left_edge,
            right_edge,
        };
        Ok(())
    }
}

fn ground_at(
    world: &PhysicsWorld3d,
    config: MotorConfig3d,
    feet_y: f32,
    limit: f32,
    foot: Vec3,
) -> Option<RayHit3d> {
    let origin = foot.with_y(feet_y + limit + 0.02);
    world
        .raycast_solids(
            origin,
            Vec3::NEG_Y,
            limit * 2.0 + 0.02,
            config.collision_mask,
        )
        .ok()
        .flatten()
        .filter(|hit| {
            hit.distance > 0.0
                && hit.normal.y > f32::EPSILON
                && hit.normal.y >= config.max_slope_angle.cos() - 0.001
        })
}
