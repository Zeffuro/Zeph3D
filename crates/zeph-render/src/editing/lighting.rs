use std::mem;

use anyhow::{Context, Result, ensure};
use zeph_asset::CookedAssetDir;

use crate::{Project, scene_lighting::validate_local_lights};

use super::{Change, EditCommand};

pub(super) fn apply(project: &mut Project, command: EditCommand) -> Result<Change> {
    let scene = match &command {
        EditCommand::SetEntityHdr { scene, .. }
        | EditCommand::SetLocalLights { scene, .. }
        | EditCommand::SetFog { scene, .. }
        | EditCommand::SetHeightFog { scene, .. }
        | EditCommand::SetShadowCascades { scene, .. }
        | EditCommand::SetBloom { scene, .. }
        | EditCommand::SetScreenEdges { scene, .. }
        | EditCommand::SetGrade { scene, .. }
        | EditCommand::SetAmbientOcclusion { scene, .. } => scene,
        _ => unreachable!("expected a lighting edit"),
    };
    let index = project.scene_index(Some(scene))?;
    match &command {
        EditCommand::SetEntityHdr { hdr, .. } => {
            project.validate_entity_hdr_change(index, hdr.as_deref())?;
        }
        EditCommand::SetLocalLights { lights, .. }
            if let Some(mut settings) = project.scenes[index].hdr().cloned() =>
        {
            settings.local_lights.clone_from(lights);
            project.validate_entity_hdr_change(index, Some(&settings))?;
        }
        _ => {}
    }
    let target = &mut project.scenes[index];
    if let EditCommand::SetEntityHdr { scene, hdr } = command {
        ensure!(
            target.can_configure_hdr(),
            "scene {scene:?} cannot configure HDR"
        );
        if let Some(settings) = &hdr {
            target
                .validate_scene_hdr_compatibility()
                .with_context(|| format!("scene {scene:?}"))?;
            settings
                .validate()
                .with_context(|| format!("scene {scene:?}"))?;
            if let Some(id) = &settings.environment_map
                && let std::collections::hash_map::Entry::Vacant(slot) =
                    project.environments.entry(id.clone())
            {
                let root = project
                    .cooked_asset_root
                    .as_deref()
                    .context("project has no cooked assets directory")?;
                slot.insert(CookedAssetDir::open(root)?.load_environment(id)?.into());
            }
        }
        let previous = mem::replace(&mut target.hdr, hdr);
        return Ok(Change::LightingSettings(index, previous));
    }
    let settings = target
        .lighting_settings_mut()
        .with_context(|| format!("scene {scene:?} has no authored lighting"))?;
    let previous = Box::new(settings.clone());
    match command {
        EditCommand::SetLocalLights { scene, lights } => {
            validate_local_lights(&lights).with_context(|| format!("scene {scene:?}"))?;
            settings.local_lights = lights;
        }
        EditCommand::SetFog { fog, .. } => {
            if let Some(fog) = fog {
                fog.validate().with_context(|| format!("scene {scene:?}"))?;
            }
            settings.fog = fog;
        }
        EditCommand::SetHeightFog { height_fog, .. } => {
            if let Some(fog) = height_fog {
                fog.validate().with_context(|| format!("scene {scene:?}"))?;
            }
            settings.height_fog = height_fog;
        }
        EditCommand::SetShadowCascades {
            shadow_cascades, ..
        } => {
            if let Some(shadows) = shadow_cascades {
                shadows
                    .validate()
                    .with_context(|| format!("scene {scene:?}"))?;
            }
            settings.shadow_cascades = shadow_cascades;
        }
        EditCommand::SetBloom { bloom, .. } => {
            if let Some(bloom) = bloom {
                bloom
                    .validate()
                    .with_context(|| format!("scene {scene:?}"))?;
            }
            settings.bloom = bloom;
        }
        EditCommand::SetScreenEdges { screen_edges, .. } => {
            if let Some(edges) = screen_edges {
                edges.validate()?;
            }
            settings.screen_edges = screen_edges;
        }
        EditCommand::SetGrade { grade, .. } => {
            if let Some(grade) = grade {
                grade
                    .validate()
                    .with_context(|| format!("scene {scene:?}"))?;
            }
            settings.grade = grade;
        }
        EditCommand::SetAmbientOcclusion {
            ambient_occlusion, ..
        } => {
            if let Some(ao) = ambient_occlusion {
                ao.validate().with_context(|| format!("scene {scene:?}"))?;
            }
            settings.ambient_occlusion = ambient_occlusion;
        }
        _ => unreachable!("expected a lighting edit"),
    }
    Ok(Change::LightingSettings(index, Some(previous)))
}
