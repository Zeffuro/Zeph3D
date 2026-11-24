use std::{collections::VecDeque, time::Duration};

use serde_json::{Value, json};
use zeph_rhi::{AlphaMode, Extent};

use crate::{
    Project, SceneRenderer,
    editing::{EditCommand, EditSession},
};

use super::*;

#[test]
fn analytic_emission_matches_queued_births_at_each_fixed_tick() {
    let emitter = ParticleEmitterSettings {
        rate: 73,
        lifetime_ticks: 17,
        max_particles: 5,
        velocity: [1.0, 0.0, 0.0],
        velocity_jitter: 0.0,
        acceleration: [0.0; 3],
        ..Default::default()
    };
    let mut queued = VecDeque::new();
    let mut remainder = 0;
    for tick in 0..180 {
        queued.retain(|born| tick - born < u64::from(emitter.lifetime_ticks));
        if tick > 0 {
            remainder += u32::from(emitter.rate);
            queued.extend(std::iter::repeat_n(tick, (remainder / FIXED_HZ) as usize));
            remainder %= FIXED_HZ;
        }
        while queued.len() > usize::from(emitter.max_particles) {
            queued.pop_front();
        }
        let particles: Vec<_> = emitter.samples(tick).collect();
        assert_eq!(particles.len(), queued.len(), "tick {tick}");
        for (particle, born) in particles.iter().zip(&queued) {
            assert_eq!(
                particle.position,
                Vec3::X * ((tick - born) as f32 / FIXED_HZ as f32)
            );
        }
    }

    let seeded = ParticleEmitterSettings {
        velocity_jitter: 1.0,
        ..emitter
    };
    let replay: Vec<_> = seeded.samples(u64::MAX).collect();
    assert_eq!(replay.len(), 5);
    assert_eq!(replay, seeded.samples(u64::MAX).collect::<Vec<_>>());
    assert_ne!(
        replay,
        ParticleEmitterSettings { seed: 2, ..seeded }
            .samples(u64::MAX)
            .collect::<Vec<_>>()
    );
}

fn manifest(geometry: Value) -> Result<Vec<u8>> {
    Ok(serde_json::to_vec(&json!({
        "version": 1, "title": "Particles", "default_scene": "particles",
        "scenes": [{"id": "particles", "title": "Particles", "background": [0, 0, 0],
                    "geometry": geometry}]
    }))?)
}

#[test]
fn renders_parented_emitters_back_to_front_in_one_draw_without_picking_them() -> Result<()> {
    let manifest = manifest(json!({
        "type": "entities", "entities": [
            {"id":"near","name":"Near","transform":{"translation":[0,0,1]}},
            {"id":"root","name":"Root","transform":{"translation":[0,0,-1]}},
            {"id":"far","name":"Far","parent":"root","transform":{"translation":[0.3,0,0]}},
            {"id":"cube","name":"Cube","visual":{"type":"cube"}}
        ],
        "particle_emitters": {
            "near":{"rate":60,"start_color":[1,0,0,1],"end_color":[1,0,0,1]},
            "far":{"rate":60,"start_color":[0,0,1,1],"end_color":[0,0,1,1]}
        }
    }))?;
    let project = Project::read_manifest(manifest.as_slice())?;
    let extent = Extent {
        width: 960,
        height: 600,
    };
    let mut preview = SceneRenderer::authored(&project, 0)?;
    let initial = preview.frame_at_current_pose(&project, extent, Duration::ZERO)?;
    assert_eq!(initial.particle_count(), 0);
    let first = Duration::from_nanos(1_000_000_000_u64.div_ceil(u64::from(FIXED_HZ)));
    let active = preview.frame_at_current_pose(&project, extent, first)?;
    assert_eq!(active.particle_count(), 2);
    active.with_frame(None, |frame| {
        frame.validate()?;
        assert_eq!(frame.draws.len(), 2);
        assert_eq!(frame.draws[0].alpha, AlphaMode::Opaque);
        let draw = frame.draws[1];
        assert_eq!(draw.alpha, AlphaMode::Blend);
        assert_eq!(draw.vertex_count, 12);
        let far = frame.vertices[draw.first_vertex as usize];
        let near = frame.vertices[draw.first_vertex as usize + QUAD_VERTICES];
        assert_eq!(far.color, [0.0, 0.0, 1.0, 1.0]);
        assert_eq!(near.color, [1.0, 0.0, 0.0, 1.0]);
        assert!(far.clip_position[3] > near.clip_position[3]);
        assert!(far.clip_position[0] > near.clip_position[0]);
        Ok(())
    })?;
    assert_eq!(
        preview
            .authored_pick_frame(extent)
            .unwrap()
            .pick([480.0, 300.0]),
        Some("cube")
    );
    Ok(())
}

#[test]
fn validates_particle_budget_and_restores_entity_attachments_with_undo() -> Result<()> {
    let rows: Vec<_> = (0..100)
        .map(
            |index| json!({"id": format!("cube-{index}"), "name":"Cube", "visual":{"type":"cube"}}),
        )
        .collect();
    let bytes = manifest(json!({"type":"entities","entities": rows}))?;
    let mut session = EditSession::read_manifest(bytes.as_slice())?;
    let set = |rate, lifetime_ticks| EditCommand::SetParticleEmitter {
        scene: "particles".into(),
        entity: "cube-0".into(),
        emitter: Some(ParticleEmitterSettings {
            rate,
            lifetime_ticks,
            max_particles: 128,
            ..Default::default()
        }),
    };
    assert!(
        session
            .execute(set(240, 600))
            .unwrap_err()
            .to_string()
            .contains("vertex submission limit")
    );
    assert!(!session.is_dirty());
    session.execute(set(100, 30))?;
    let attached = session.manifest_json()?;
    session.execute(EditCommand::DeleteEntity {
        scene: "particles".into(),
        entity: "cube-0".into(),
    })?;
    let scene = session.project().scenes[0].entities().unwrap();
    assert!(scene.particle_emitter("cube-0").is_none());
    session.execute(EditCommand::Undo {})?;
    assert_eq!(session.manifest_json()?, attached);
    let reopened = EditSession::read_manifest(attached.as_slice())?;
    assert_eq!(
        reopened.project().scenes[0]
            .entities()
            .unwrap()
            .particle_emitter("cube-0")
            .unwrap()
            .rate,
        100
    );
    Ok(())
}
