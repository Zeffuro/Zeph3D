use anyhow::{Context, Result};
use glam::Mat4;
use zeph_rhi::Vertex;
use zeph_scene::{EntityId, Runtime};

use crate::{
    Project, Scene, character::CharacterScene, navigation::NavigationScene, runtime_ui::RuntimeUi,
};

use super::{SceneRenderer, duel::DuelScene, navigation as board};

impl SceneRenderer {
    pub fn refresh_runtime_hud(&mut self, project: &Project) -> Result<()> {
        let Some(ui) = &mut self.runtime_ui else {
            return Ok(());
        };
        let scene = project
            .scenes
            .get(self.scene)
            .context("scene index outside project")?;
        update_hud(
            ui,
            scene,
            self.character.as_deref(),
            self.navigation.as_deref(),
            self.duel.as_deref(),
            self.runtime.as_ref(),
        )
    }
}

pub(super) fn cube_colors(
    board: Option<&board::BoardView>,
    duel: Option<&DuelScene>,
    entity: EntityId,
) -> Option<&'static [[f32; 4]; 6]> {
    board
        .map(|board| board.cube_colors(entity))
        .or_else(|| duel.and_then(|duel| duel.cube_colors(entity)))
}

pub(super) fn append_guides(
    character: Option<&CharacterScene>,
    navigation: Option<&NavigationScene>,
    duel: Option<&DuelScene>,
    clip: impl Fn() -> Mat4,
    vertices: &mut Vec<Vertex>,
) {
    if let Some(character) = character {
        crate::trial_view::append(character, &clip, vertices);
    }
    if let Some(navigation) = navigation {
        let clip = clip();
        board::append_guides(navigation, clip, vertices);
        if let Some((center, radius, pulse)) = navigation.lane_burst() {
            crate::trial_view::append_burst(clip, center, radius, pulse, vertices);
        }
    }
    if let Some(duel) = duel {
        duel.append_boxes(clip(), vertices);
    }
}

pub(super) fn update_hud(
    ui: &mut RuntimeUi,
    scene: &Scene,
    character: Option<&CharacterScene>,
    navigation: Option<&NavigationScene>,
    duel: Option<&DuelScene>,
    runtime: Option<&Runtime>,
) -> Result<()> {
    let Some(document) = scene.effective_runtime_ui() else {
        return Ok(());
    };
    document.update_gameplay_labels(ui, scene.entities(), runtime)?;
    if let Some(labels) = document.trial_hud()
        && let Some(summary) = character.and_then(CharacterScene::trial_summary)
    {
        ui.set_trial(labels, summary)?;
    }
    if let Some(labels) = document.lane_hud()
        && let Some(summary) = navigation.and_then(NavigationScene::lane_summary)
    {
        ui.set_lane(labels, summary)?;
    }
    if let Some(labels) = document.duel_hud()
        && let Some(summary) = duel.and_then(DuelScene::readout)
    {
        ui.set_duel(labels, summary)?;
    }
    Ok(())
}
