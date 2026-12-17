use std::mem;

use anyhow::{Context, Result};
use glam::EulerRot;
use serde::Serialize;
use zeph_asset::AssetId;
use zeph_scene::LocalTransform;

use crate::{
    Entity, EntityScene, EntityTransform, EntityVisual, Geometry, Project, Scene, ViewStyle,
    demo_pose::{HIERARCHY_CHILDREN, spin},
};

use super::{Change, EditSession};

#[derive(Debug, Serialize)]
pub struct DemoConversionPreview {
    pub scene: String,
    pub source: &'static str,
    pub tick: u32,
    pub spin_radians_per_second: f32,
    pub entities: Vec<Entity>,
}

enum Demo<'a> {
    Cube,
    Hierarchy,
    Mesh(&'a AssetId),
}

impl Demo<'_> {
    fn kind(&self) -> &'static str {
        match self {
            Self::Cube => "cube",
            Self::Hierarchy => "hierarchy",
            Self::Mesh(_) => "mesh",
        }
    }
}

impl Scene {
    pub fn can_convert_demo_geometry(&self) -> bool {
        demo(self).is_some()
    }
}

impl EditSession {
    pub fn preview_demo_conversion(&self, scene: &str, tick: u32) -> Result<DemoConversionPreview> {
        let index = self.project.scene_index(Some(scene))?;
        let (candidate, source, spin_radians_per_second) = candidate(&self.project, index, tick)?;
        let Geometry::Entities(entities) = candidate.geometry else {
            unreachable!("demo conversion builds authored entities");
        };
        Ok(DemoConversionPreview {
            scene: candidate.id,
            source,
            tick,
            spin_radians_per_second,
            entities: entities.entities,
        })
    }
}

pub(super) fn apply(project: &mut Project, scene: &str, tick: u32) -> Result<Change> {
    let index = project.scene_index(Some(scene))?;
    let (candidate, _, _) = candidate(project, index, tick)?;
    let original = mem::replace(&mut project.scenes[index], candidate);
    Ok(Change::ConvertedScene(index, Box::new(original)))
}

fn candidate(project: &Project, index: usize, tick: u32) -> Result<(Scene, &'static str, f32)> {
    let scene = &project.scenes[index];
    let (demo, rate) = demo(scene).with_context(|| {
        format!("scene {:?} cannot be converted; choose a standard cube, parented-cube or cooked mesh demo", scene.id)
    })?;
    let source = demo.kind();
    let root = LocalTransform {
        rotation: spin(rate).rotation(u64::from(tick)).normalize(),
        ..Default::default()
    };
    let entities = match demo {
        Demo::Cube => vec![entity("cube", "Cube", None, root, Some(EntityVisual::Cube))],
        Demo::Hierarchy => {
            let mut entities = vec![entity("assembly", "Assembly", None, root, None)];
            entities.extend(HIERARCHY_CHILDREN.iter().map(|child| {
                entity(
                    child.id,
                    child.name,
                    Some("assembly"),
                    child.local(),
                    Some(EntityVisual::Cube),
                )
            }));
            entities
        }
        Demo::Mesh(asset) => vec![entity(
            "mesh",
            "Mesh",
            None,
            root,
            Some(EntityVisual::Mesh {
                asset: asset.clone(),
                material: None,
            }),
        )],
    };
    let entities = EntityScene::new(entities);
    project.validate_entity_assets(index, &entities)?;
    let candidate = Scene {
        id: scene.id.clone(),
        title: scene.title.clone(),
        editor_folder: scene.editor_folder.clone(),
        cameras: scene.cameras.clone(),
        camera_terrain_probe: Default::default(),
        source_mesh_coordinates: false,
        occlusion_culling: false,
        background: scene.background,
        style: scene.style,
        projection: scene.projection,
        runtime_ui: scene.runtime_ui.clone(),
        runtime_ui_mode: scene.runtime_ui_mode,
        inherited_runtime_ui: scene.inherited_runtime_ui.clone(),
        hdr: scene.hdr.clone(),
        alpha_to_coverage: scene.alpha_to_coverage,
        material_anisotropy: scene.material_anisotropy,
        geometry: Geometry::Entities(entities),
    };
    candidate.validate()?;
    if let Some(ui) = candidate.effective_runtime_ui()
        && let Some(document) = project.runtime_ui(ui.document())
    {
        project.validate_scene_ui_binding(&candidate, ui, document)?;
    }
    Ok((candidate, source, rate))
}

fn demo(scene: &Scene) -> Option<(Demo<'_>, f32)> {
    if scene.style != ViewStyle::Standard {
        return None;
    }
    match &scene.geometry {
        Geometry::Cube {
            spin_radians_per_second,
        } => Some((Demo::Cube, *spin_radians_per_second)),
        Geometry::Hierarchy {
            spin_radians_per_second,
        } => Some((Demo::Hierarchy, *spin_radians_per_second)),
        Geometry::Mesh {
            asset,
            spin_radians_per_second,
        } => Some((Demo::Mesh(asset), *spin_radians_per_second)),
        _ => None,
    }
}

fn entity(
    id: &str,
    name: &str,
    parent: Option<&str>,
    local: LocalTransform,
    visual: Option<EntityVisual>,
) -> Entity {
    let (x, y, z) = local
        .rotation
        .as_dquat()
        .normalize()
        .to_euler(EulerRot::XYZ);
    Entity {
        id: id.into(),
        name: name.into(),
        parent: parent.map(str::to_owned),
        transform: EntityTransform {
            translation: local.translation.to_array(),
            rotation_degrees: [x, y, z].map(|radians| radians.to_degrees() as f32),
            scale: local.scale.to_array(),
        },
        visual,
        components: Default::default(),
    }
}

#[cfg(test)]
mod tests {
    use std::{path::Path, time::Duration};

    use zeph_rhi::Extent;
    use zeph_scene::FIXED_HZ;

    use crate::{SceneRenderer, editing::EditCommand};

    use super::*;

    fn showcase() -> Result<EditSession> {
        EditSession::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase"))
    }

    fn positions(session: &EditSession, scene: &str, tick: u32) -> Result<Vec<[f32; 4]>> {
        let project = session.project();
        let index = project.scene_index(Some(scene))?;
        let mut renderer = SceneRenderer::authored(project, index)?;
        let extent = Extent {
            width: 960,
            height: 600,
        };
        for sample in 0..tick {
            renderer.frame_at_current_pose(project, extent, tick_time(sample))?;
        }
        Ok(renderer
            .frame_at_current_pose(project, extent, tick_time(tick))?
            .projected_positions()
            .collect())
    }

    fn tick_time(tick: u32) -> Duration {
        Duration::from_nanos((u64::from(tick) * 1_000_000_000).div_ceil(u64::from(FIXED_HZ)))
    }

    #[test]
    fn conversion_preserves_fixed_pose_and_history_for_supported_showcase_scenes() -> Result<()> {
        let mut session = showcase()?;
        let original = session.manifest_json()?;
        for (scene, tick, count) in [
            ("cube", 0, 1),
            ("hierarchy", 77, 3),
            ("beacon", 45, 1),
            ("gltf-texture-samplers", 91, 1),
        ] {
            let before = positions(&session, scene, tick)?;
            let before_assets = session
                .inspect_scene(scene)?
                .assets
                .into_iter()
                .cloned()
                .collect::<Vec<_>>();
            let preview = session.preview_demo_conversion(scene, tick)?;
            assert_eq!(preview.entities.len(), count);
            assert_eq!(session.manifest_json()?, original);
            assert!(!session.is_dirty());
            session.execute(EditCommand::ConvertDemoGeometry {
                scene: scene.into(),
                tick,
            })?;
            assert!(session.is_dirty());
            let converted = session.inspect_scene(scene)?;
            assert_eq!(
                converted.scene.entities().unwrap().entities,
                preview.entities
            );
            assert_eq!(
                converted.assets.into_iter().cloned().collect::<Vec<_>>(),
                before_assets
            );
            let after = positions(&session, scene, 0)?;
            assert!(!after.is_empty());
            assert_eq!(before.len(), after.len());
            for (index, (a, b)) in before.iter().zip(&after).enumerate() {
                assert!(
                    a.iter().zip(b).all(|(a, b)| (a - b).abs() <= 2e-5),
                    "{scene} vertex {index}: {a:?} vs {b:?}"
                );
            }
            assert_eq!(positions(&session, scene, 16)?, after);
            let saved = session.manifest_json()?;
            session.execute(EditCommand::Undo {})?;
            assert_eq!(session.manifest_json()?, original);
            assert!(!session.is_dirty());
            session.execute(EditCommand::Redo {})?;
            assert_eq!(session.manifest_json()?, saved);
            session.execute(EditCommand::Undo {})?;
        }
        Ok(())
    }

    #[test]
    fn unsupported_and_in_transaction_conversions_leave_the_source_intact() -> Result<()> {
        let mut session = showcase()?;
        let original = session.manifest_json()?;
        for scene in ["triangle", "normals", "entity-workshop"] {
            assert!(session.preview_demo_conversion(scene, 0).is_err());
            assert!(
                session
                    .execute(EditCommand::ConvertDemoGeometry {
                        scene: scene.into(),
                        tick: 0
                    })
                    .is_err()
            );
        }
        session.begin_transaction()?;
        assert!(
            session
                .preview_transaction([EditCommand::ConvertDemoGeometry {
                    scene: "cube".into(),
                    tick: 0
                }])
                .is_err()
        );
        session.cancel_transaction()?;
        assert_eq!(session.manifest_json()?, original);
        assert!(!session.can_undo());
        Ok(())
    }
}
