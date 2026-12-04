use anyhow::{Context, Result, bail, ensure};
use glam::{Quat, Vec3};
use gltf::{
    accessor::DataType,
    animation::{Channel, Interpolation, Property, util::ReadOutputs},
    json::{accessor::Type, validation::Checked},
};
use zeph_asset::{AnimationClip, JointKeyframe, JointTransform};

use super::{MAX_CLIPS, reserve_bytes};
use crate::preflight::{self, AccessorKind};

#[derive(Clone, Copy)]
pub(super) enum ImportMode<'a> {
    Embedded,
    Bound { ignored_nodes: &'a [bool] },
}

pub(super) fn import(
    document: &gltf::Document,
    buffers: &[Vec<u8>],
    joints: &[zeph_asset::SkeletonJoint],
    node_to_joint: &[Option<u16>],
    budget: &mut usize,
    mode: ImportMode<'_>,
) -> Result<(Vec<AnimationClip>, Vec<String>)> {
    let mut clips = Vec::new();
    let mut names = Vec::new();
    for animation in document.animations() {
        let index = animation.index();
        let mut channels = vec![[None, None, None]; joints.len()];
        let mut used = false;
        let json = &document.as_json().animations[index];
        for (channel, raw) in animation.channels().zip(&json.channels) {
            let node = raw.target.node.value();
            let joint = *node_to_joint
                .get(node)
                .context("unknown glTF animation target node")?;
            let Checked::Valid(property) = raw.target.path else {
                bail!("invalid glTF animation {index} target property");
            };
            let Some(joint) = joint else {
                if let ImportMode::Bound { ignored_nodes } = mode
                    && !ignored_nodes[node]
                {
                    let name = document.as_json().nodes[node].name.as_deref();
                    bail!(
                        "External clip {:?} targets {name:?} (node {node}) outside the compatible skeleton. Export the clip on the target rig.",
                        animation.name().unwrap_or("(unnamed)")
                    );
                }
                continue;
            };
            let slot = match property {
                Property::Translation => 0,
                Property::Rotation => 1,
                Property::Scale => 2,
                Property::MorphTargetWeights => bail!("glTF morph animation is not supported"),
            };
            ensure!(
                document.as_json().nodes[node].matrix.is_none(),
                "glTF animation {index} targets the TRS of matrix node {node}"
            );
            ensure!(
                channels[usize::from(joint)][slot]
                    .replace(channel)
                    .is_none(),
                "glTF animation {index} repeats {property:?} at node {node}"
            );
            used = true;
        }
        if !used {
            continue;
        }
        ensure!(
            clips.len() < MAX_CLIPS,
            "too many glTF skin animation clips"
        );
        let name = match (animation.name(), mode) {
            (Some(name), _) => name.to_owned(),
            (None, ImportMode::Embedded) => format!("Clip {}", index + 1),
            (None, ImportMode::Bound { .. }) => {
                bail!("External animation {} needs a unique clip name.", index + 1)
            }
        };
        reserve_bytes(budget, 8 + name.len() + channels.len() * size_of::<u32>())?;
        let mut duration = 0.0_f32;
        let mut tracks = Vec::with_capacity(channels.len());
        for (index, (channels, joint)) in channels.into_iter().zip(joints).enumerate() {
            let [translation, rotation, scale] = channels;
            let track = read_track(
                document,
                buffers,
                translation,
                rotation,
                scale,
                joint.rest,
                budget,
            )
            .with_context(|| format!("glTF animation {name:?} skin joint {index}"))?;
            if let Some(key) = track.last() {
                duration = duration.max(key.time);
            }
            tracks.push(track);
        }
        if duration == 0.0 {
            // A glTF pose can have a single key at zero. Playback requires a positive duration.
            duration = 1.0 / 60.0;
        }
        clips.push(AnimationClip { duration, tracks });
        names.push(name);
    }
    if matches!(mode, ImportMode::Embedded) && document.animations().len() == 0 {
        clips.push(AnimationClip {
            duration: 1.0,
            tracks: vec![Vec::new(); joints.len()],
        });
        names.push("Rest".to_owned());
    }
    ensure!(
        !clips.is_empty(),
        "{}",
        match mode {
            ImportMode::Embedded => "glTF animations do not target the selected skin hierarchy",
            ImportMode::Bound { .. } => {
                "The donor has no clips that animate the target rig. Choose a file with named clips on that rig."
            }
        }
    );
    Ok((clips, names))
}

fn read_track(
    document: &gltf::Document,
    buffers: &[Vec<u8>],
    translation: Option<Channel<'_>>,
    rotation: Option<Channel<'_>>,
    scale: Option<Channel<'_>>,
    rest: JointTransform,
    budget: &mut usize,
) -> Result<Vec<JointKeyframe>> {
    let translation = translation
        .map(|channel| read_vectors(channel, document, buffers, *budget))
        .transpose()?;
    let rotation = rotation
        .map(|channel| read_rotations(channel, document, buffers, *budget))
        .transpose()?;
    let scale = scale
        .map(|channel| read_vectors(channel, document, buffers, *budget))
        .transpose()?;
    let samples = [
        translation.as_ref().map_or(&[][..], |curve| &curve.times),
        rotation.as_ref().map_or(&[][..], |curve| &curve.times),
        scale.as_ref().map_or(&[][..], |curve| &curve.times),
    ];
    let mut available = samples;
    let mut track = Vec::new();
    // Merge sorted times without allocating an additional combined timeline.
    while let Some(time) = available
        .iter()
        .filter_map(|keys| keys.first().copied())
        .min_by(f32::total_cmp)
    {
        reserve_bytes(budget, size_of::<JointKeyframe>())?;
        let translation = translation.as_ref().map_or(rest.translation, |curve| {
            curve.sample(time, Vec3::lerp).to_array()
        });
        let rotation = rotation.as_ref().map_or(rest.rotation, |curve| {
            curve.sample(time, Quat::slerp).normalize().to_array()
        });
        let scale = scale.as_ref().map_or(rest.scale, |curve| {
            curve.sample(time, Vec3::lerp).to_array()
        });
        track.push(JointKeyframe {
            time,
            transform: JointTransform {
                translation,
                rotation,
                scale,
            },
        });
        for keys in &mut available {
            if keys.first() == Some(&time) {
                *keys = &keys[1..];
            }
        }
    }
    Ok(track)
}

struct Curve<T> {
    times: Vec<f32>,
    values: Vec<T>,
}

impl<T: Copy> Curve<T> {
    fn sample(&self, time: f32, interpolate: impl FnOnce(T, T, f32) -> T) -> T {
        let next = self.times.partition_point(|key| *key <= time);
        if next == 0 {
            return self.values[0];
        }
        let previous = next - 1;
        if next == self.times.len() || time == self.times[previous] {
            return self.values[previous];
        }
        let fraction = (time - self.times[previous]) / (self.times[next] - self.times[previous]);
        interpolate(self.values[previous], self.values[next], fraction)
    }
}

fn read_vectors(
    channel: Channel<'_>,
    document: &gltf::Document,
    buffers: &[Vec<u8>],
    budget: usize,
) -> Result<Curve<Vec3>> {
    let (times, outputs) = read_channel(
        channel,
        document,
        buffers,
        AccessorKind::Float(Type::Vec3),
        budget,
    )?;
    let (ReadOutputs::Translations(values) | ReadOutputs::Scales(values)) = outputs else {
        bail!("invalid glTF translation or scale accessor");
    };
    Ok(Curve {
        times,
        values: values.map(Vec3::from_array).collect(),
    })
}

fn read_rotations(
    channel: Channel<'_>,
    document: &gltf::Document,
    buffers: &[Vec<u8>],
    budget: usize,
) -> Result<Curve<Quat>> {
    let tolerance = match channel.sampler().output().data_type() {
        DataType::I8 => 0.016,
        DataType::U8 => 0.008,
        _ => 0.0001,
    };
    let (times, outputs) =
        read_channel(channel, document, buffers, AccessorKind::Rotation, budget)?;
    let ReadOutputs::Rotations(values) = outputs else {
        bail!("invalid glTF rotation accessor");
    };
    let mut rotations = Vec::with_capacity(times.len());
    for value in values.into_f32() {
        let rotation = Quat::from_array(value);
        ensure!(
            (rotation.length_squared() - 1.0).abs() <= tolerance,
            "glTF animation rotation must be a unit quaternion"
        );
        rotations.push(rotation.normalize());
    }
    Ok(Curve {
        times,
        values: rotations,
    })
}

fn read_channel<'a>(
    channel: Channel<'_>,
    document: &gltf::Document,
    buffers: &'a [Vec<u8>],
    output_kind: AccessorKind,
    budget: usize,
) -> Result<(Vec<f32>, ReadOutputs<'a>)> {
    let sampler = channel.sampler();
    ensure!(
        sampler.interpolation() == Interpolation::Linear,
        "only LINEAR glTF animation interpolation is supported"
    );
    let input = sampler.input();
    let output = sampler.output();
    let json = document.as_json();
    preflight::bounds(
        json,
        &json.accessors[input.index()],
        AccessorKind::Float(Type::Scalar),
    )
    .context("glTF animation sampler time accessor")?;
    preflight::bounds(json, &json.accessors[output.index()], output_kind)
        .context("glTF animation sampler value accessor")?;
    ensure!(
        input.count() == output.count(),
        "glTF animation sample counts do not match"
    );
    ensure!(
        input.count() <= budget / size_of::<JointKeyframe>(),
        "glTF animation samples exceed the skin size limit"
    );
    let reader = channel.reader(|buffer| buffers.get(buffer.index()).map(Vec::as_slice));
    let inputs = reader
        .read_inputs()
        .context("unreadable glTF animation times")?;
    let mut times = Vec::with_capacity(input.count());
    let mut previous = f32::NEG_INFINITY;
    for time in inputs {
        ensure!(
            time.is_finite() && time >= 0.0 && time > previous,
            "glTF animation times must be finite, nonnegative and strictly increasing"
        );
        times.push(time);
        previous = time;
    }
    let outputs = reader
        .read_outputs()
        .context("unreadable glTF animation values")?;
    Ok((times, outputs))
}
