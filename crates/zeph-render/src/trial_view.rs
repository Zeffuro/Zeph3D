use glam::{Mat4, Vec3};
use zeph_rhi::Vertex;

use crate::{Targeting, TrialSettings, character::CharacterScene};

const GUIDE: [f32; 4] = [0.09, 0.28, 0.49, 1.0];
const PULSE: [f32; 4] = [0.05, 0.92, 0.72, 1.0];
const RIBBON_VERTICES: usize = 6;
const MARKER_VERTICES: usize = 2 * RIBBON_VERTICES;
const BURST_SIDES: usize = 24;

pub(super) fn vertex_reserve(shape: Targeting) -> usize {
    RIBBON_VERTICES
        * match shape {
            Targeting::Ray { .. } => 2,
            Targeting::Burst { .. } => BURST_SIDES,
        }
}

pub(super) fn trial_vertex_reserve(trial: &TrialSettings) -> anyhow::Result<usize> {
    let slots = trial.delivery.capacity(trial.ability)?;
    Ok(if slots == 0 {
        vertex_reserve(trial.ability.targeting)
    } else {
        RIBBON_VERTICES + MARKER_VERTICES * (slots + 1)
    })
}

pub(super) fn append(
    character: &CharacterScene,
    camera: impl FnOnce() -> Mat4,
    vertices: &mut Vec<Vertex>,
) {
    let Some((origin, direction, shape, pulse)) = character.trial_aim() else {
        return;
    };
    let clip = camera();
    let base = character.position() + Vec3::Y * 0.045;
    match shape {
        Targeting::Ray { range } => {
            let guide = direction * range.min(1.0);
            ribbon(clip, base, base + guide, 0.035, GUIDE, vertices);
            if character.traveling_trial() {
                for (center, direction) in character.trial_flight_markers() {
                    pulse_marker(clip, center, direction, 0.065, vertices);
                }
                if let Some(endpoint) = character.trial_pulse_endpoint() {
                    pulse_marker(clip, endpoint, direction, 0.12, vertices);
                }
            } else if pulse && let Some(endpoint) = character.trial_pulse_endpoint() {
                ribbon(clip, origin, endpoint, 0.04, PULSE, vertices);
            }
        }
        Targeting::Burst { radius } => {
            append_burst(clip, base, radius, pulse, vertices);
        }
    }
}

pub(super) fn append_burst(
    clip: Mat4,
    base: Vec3,
    radius: f32,
    pulse: bool,
    vertices: &mut Vec<Vertex>,
) {
    let color = if pulse { PULSE } else { GUIDE };
    let point = |index: usize| {
        let angle = index as f32 * std::f32::consts::TAU / BURST_SIDES as f32;
        let (sin, cos) = angle.sin_cos();
        base + Vec3::new(cos, 0.0, sin) * radius
    };
    for index in 0..BURST_SIDES {
        ribbon(clip, point(index), point(index + 1), 0.025, color, vertices);
    }
}
fn ribbon(clip: Mat4, start: Vec3, end: Vec3, width: f32, color: [f32; 4], out: &mut Vec<Vertex>) {
    let Some(side) = Vec3::Y.cross(end - start).try_normalize() else {
        return;
    };
    append_strip(clip, start, end, side * width, color, out);
}

fn pulse_marker(clip: Mat4, center: Vec3, direction: Vec3, width: f32, out: &mut Vec<Vertex>) {
    let start = center - direction * width * 2.0;
    let end = center + direction * width;
    append_strip(clip, start, end, Vec3::Y * width, PULSE, out);
    ribbon(clip, start, end, width, PULSE, out);
}

fn append_strip(
    clip: Mat4,
    start: Vec3,
    end: Vec3,
    offset: Vec3,
    color: [f32; 4],
    out: &mut Vec<Vertex>,
) {
    for point in [
        start - offset,
        start + offset,
        end + offset,
        start - offset,
        end + offset,
        end - offset,
    ] {
        out.push(Vertex {
            clip_position: (clip * point.extend(1.0)).to_array(),
            color,
            ..Default::default()
        });
    }
}

#[cfg(test)]
mod tests {
    use anyhow::Result;
    use serde_json::json;

    use crate::Project;

    #[test]
    fn authored_vertex_budget_reserves_space_for_the_trial_guide() -> Result<()> {
        let mut entities = vec![
            json!({"id":"actor","name":"Actor"}),
            json!({"id":"target","name":"Target"}),
        ];
        entities.extend(
            (0..110).map(
                |id| json!({"id":format!("cube-{id}"),"name":"Cube","visual":{"type":"cube"}}),
            ),
        );
        let manifest = |targeting| {
            json!({
            "version":1,"title":"Trial","default_scene":"trial","scenes":[{
                "id":"trial","title":"Trial","background":[0,0,0],
                "geometry":{"type":"entities","entities":entities,"character":{
                    "actor":"actor","colliders":[],"trial":{
                        "ability":{"targeting":targeting,"damage":10,"cooldown_ticks":12},
                        "team":1,"health":100,"targets":[{"entity":"target","team":2,"health":10,"radius":0.5}]
                    }
                }}
            }]
        }).to_string()
        };
        Project::read_manifest(manifest(json!({"kind":"ray","range":3})).as_bytes())?;
        let error = Project::read_manifest(manifest(json!({"kind":"burst","radius":3})).as_bytes())
            .unwrap_err();
        assert!(format!("{error:#}").contains("vertex submission limit"));
        Ok(())
    }
}
