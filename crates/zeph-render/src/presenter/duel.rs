use std::collections::HashMap;

use anyhow::{Context, Result};
use glam::{Mat4, Vec3};
use serde::Serialize;
use zeph_gameplay::duel::{Duel, DuelBoxes, DuelInput, DuelOutcome};
use zeph_input::{Action, PlayerActions};
use zeph_rhi::{Extent, Vertex};
use zeph_scene::{EntityId, Runtime};

use crate::{
    DuelBox, DuelInputFrame, DuelSettings, DuelSnapshot, EntityScene, ViewStyle, camera::Camera,
    geometry, materials::View,
};

pub(crate) const BOX_VERTICES: usize = 2 * 3 * 4 * 6;

#[derive(Serialize)]
pub struct DuelReport {
    pub state: DuelSnapshot,
    pub hash: String,
    pub boxes: [DuelBoxes; 2],
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct DuelReadout {
    pub outcome: DuelOutcome,
    pub health: [u16; 2],
    pub seconds: u32,
    pub frozen: bool,
}

pub(super) struct DuelScene {
    state: Option<Duel>,
    handles: [EntityId; 2],
    base: [Vec3; 2],
    last_x: [Option<i32>; 2],
    center: f32,
    world_per_unit: f32,
    stage: f32,
    height: f32,
    show_boxes: bool,
}

impl DuelScene {
    pub fn new(
        settings: &DuelSettings,
        scene: &EntityScene,
        entities: &HashMap<EntityId, String>,
        runtime: &mut Runtime,
        play: bool,
    ) -> Result<Self> {
        let find_handle = |id: &str| {
            entities
                .iter()
                .find_map(|(&handle, name)| (name == id).then_some(handle))
                .with_context(|| format!("missing duel fighter {id:?}"))
        };
        let find_base = |id: &str| {
            scene
                .entities
                .iter()
                .find(|entity| entity.id == id)
                .map(|entity| Vec3::from_array(entity.transform.translation))
                .with_context(|| format!("missing authored duel fighter {id:?}"))
        };
        let [one, two] = &settings.fighters;
        let base = [find_base(one)?, find_base(two)?];
        let world_per_unit = f32::from(settings.units_per_world).recip();
        let height = [settings.rules.hurtbox, settings.rules.strike.hitbox]
            .into_iter()
            .map(|bounds| bounds.y + i32::from(bounds.half_height))
            .max()
            .unwrap_or(1);
        let mut duel = Self {
            state: play.then(|| Duel::new(settings.rules)).transpose()?,
            handles: [find_handle(one)?, find_handle(two)?],
            base,
            last_x: [None; 2],
            center: 0.5 * (base[0].x + base[1].x),
            world_per_unit,
            stage: settings.stage_half_width(),
            height: height as f32 * world_per_unit,
            show_boxes: settings.show_boxes,
        };
        duel.publish(runtime)?;
        Ok(duel)
    }

    pub fn state(&self) -> Option<&Duel> {
        self.state.as_ref()
    }

    pub fn view(&self, camera: &Camera, extent: Extent, style: ViewStyle) -> View {
        camera.duel(extent, style, self.center, self.stage, self.height)
    }

    pub fn cube_colors(&self, handle: EntityId) -> Option<&'static [[f32; 4]; 6]> {
        const FIRST: [[f32; 4]; 6] = geometry::face_shades([0.06, 0.67, 0.84]);
        const SECOND: [[f32; 4]; 6] = geometry::face_shades([0.92, 0.34, 0.14]);
        self.handles
            .iter()
            .position(|&id| id == handle)
            .map(|index| if index == 0 { &FIRST } else { &SECOND })
    }

    pub fn append_boxes(&self, clip: Mat4, out: &mut Vec<Vertex>) {
        let Some(state) = self.state.as_ref().filter(|_| self.show_boxes) else {
            return;
        };
        for player in 0..2 {
            let boxes = state.boxes(player);
            self.draw_box(clip, boxes.push, [0.87, 0.64, 0.12, 1.0], out);
            self.draw_box(clip, boxes.hurt, [0.35, 0.8, 0.98, 1.0], out);
            if let Some(hit) = boxes.hit {
                self.draw_box(clip, hit, [0.95, 0.19, 0.26, 1.0], out);
            }
        }
    }

    fn draw_box(&self, clip: Mat4, bounds: DuelBox, color: [f32; 4], out: &mut Vec<Vertex>) {
        let scale = self.world_per_unit;
        let x = self.center + bounds.x as f32 * scale;
        let y = bounds.y as f32 * scale;
        let width = f32::from(bounds.half_width) * scale;
        let height = f32::from(bounds.half_height) * scale;
        let line = (self.stage * 0.0035).min(width).min(height);
        let [left, right, bottom, top] = [x - width, x + width, y - height, y + height];
        for [l, r, b, t] in [
            [left, right, bottom, bottom + line],
            [left, right, top - line, top],
            [left, left + line, bottom, top],
            [right - line, right, bottom, top],
        ] {
            for [x, y] in [[l, b], [r, b], [r, t], [l, b], [r, t], [l, t]] {
                let clip = clip * Vec3::new(x, y, 0.0).extend(1.0);
                out.push(Vertex {
                    clip_position: [clip.x, clip.y, clip.w * 0.998, clip.w],
                    color,
                    ..Default::default()
                });
            }
        }
    }

    fn step(&mut self, players: [&PlayerActions; 2], runtime: &mut Runtime) -> Result<()> {
        let Some(state) = &mut self.state else {
            return Ok(());
        };
        let reset = players.iter().any(|actions| actions.pressed(Action::Reset));
        let inputs = players.map(|actions| DuelInput {
            left: actions.held(Action::MoveLeft) || actions.pressed(Action::MoveLeft),
            right: actions.held(Action::MoveRight) || actions.pressed(Action::MoveRight),
            attack_pressed: actions.pressed(Action::Ability),
        });
        state.step(inputs, reset)?;
        self.publish(runtime)
    }

    fn publish(&mut self, runtime: &mut Runtime) -> Result<()> {
        let Some(state) = &self.state else {
            return Ok(());
        };
        for (index, previous) in self.last_x.iter_mut().enumerate() {
            let fighter = state.fighter(index);
            if *previous != Some(fighter.x) {
                let mut pose = self.base[index];
                pose.x = self.center + fighter.x as f32 * self.world_per_unit;
                runtime.publish_translation(self.handles[index], pose)?;
                *previous = Some(fighter.x);
            }
        }
        Ok(())
    }

    pub fn readout(&self) -> Option<DuelReadout> {
        let state = self.state.as_ref()?;
        let (outcome, round_tick, round_ticks, hitstop) = state.status();
        Some(DuelReadout {
            outcome,
            health: [state.fighter(0).health, state.fighter(1).health],
            seconds: round_ticks
                .saturating_sub(round_tick)
                .div_ceil(zeph_scene::FIXED_HZ),
            frozen: hitstop != 0,
        })
    }
}

impl super::SceneRenderer {
    pub fn has_fixed_actor_input(&self) -> bool {
        self.has_character()
            || self.has_movement_2d()
            || self.has_rigid_bodies_3d()
            || self.spatial_motors.is_some()
            || self.has_navigation()
            || self.has_duel()
            || self.animation_machines
            || self.has_bone_trigger_physics()
    }

    pub fn has_duel(&self) -> bool {
        self.duel.as_ref().and_then(|duel| duel.state()).is_some()
    }

    pub fn duel_report(&self) -> Result<Option<DuelReport>> {
        self.duel
            .as_ref()
            .and_then(|duel| duel.state())
            .map(|duel| {
                let state = duel.snapshot();
                let hash = blake3::hash(&serde_json::to_vec(&state)?)
                    .to_hex()
                    .to_string();
                Ok(DuelReport {
                    state,
                    hash,
                    boxes: [duel.boxes(0), duel.boxes(1)],
                })
            })
            .transpose()
    }

    pub fn duel_history(&self) -> impl DoubleEndedIterator<Item = DuelInputFrame> + '_ {
        self.duel
            .as_ref()
            .and_then(|duel| duel.state())
            .into_iter()
            .flat_map(|duel| duel.history().copied())
    }

    pub fn restore_duel(&mut self, snapshot: DuelSnapshot) -> Result<()> {
        let (duel, runtime) = self
            .duel
            .as_mut()
            .zip(self.runtime.as_mut())
            .context("Start Play in a duel scene to restore a snapshot")?;
        duel.state
            .as_mut()
            .context("There is no active duel")?
            .restore(snapshot)?;
        duel.publish(runtime)
    }

    pub fn apply_player_inputs(&mut self, players: [&PlayerActions; 2]) -> Result<()> {
        if let Some((duel, runtime)) = self.duel.as_mut().zip(self.runtime.as_mut()) {
            if self.animation_machines {
                runtime.set_fixed_gameplay_input::<crate::animation_machine_runtime::AnimationMachines>(players[0]);
            }
            if self.behavior_machines {
                runtime
                    .set_fixed_gameplay_input::<crate::behavior_machine_runtime::BehaviorMachines>(
                        players[0],
                    );
            }
            zeph_profile::scope!("Duel fixed step");
            duel.step(players, runtime)?;
            if self.standalone_physics_3d.is_some() || self.spatial_motors.is_some() {
                self.step_actor_motion(players[0])?;
            }
            Ok(())
        } else {
            self.apply_input(players[0])
        }
    }
}
