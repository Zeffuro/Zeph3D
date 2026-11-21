use std::collections::HashMap;

use anyhow::{Context, Result};
use zeph_scene::{Runtime, Visual};

use crate::{
    Project,
    entity_scene::{EntityScene, EntityVisual},
};

pub(super) fn spawn(runtime: &mut Runtime, project: &Project, scene: &EntityScene) -> Result<()> {
    let mut spawned = HashMap::with_capacity(scene.entities.len());
    for index in scene.ordered()? {
        let entity = &scene.entities[index];
        let parent = entity
            .parent
            .as_deref()
            .map(|id| spawned.get(id).copied().context("missing runtime parent"))
            .transpose()?;
        let visual = match &entity.visual {
            Some(EntityVisual::Cube) => Some(Visual::Cube),
            Some(EntityVisual::Mesh { asset }) => {
                let mesh = project
                    .mesh_ids
                    .get(asset)
                    .with_context(|| format!("missing asset {asset}"))?;
                Some(Visual::Mesh(*mesh))
            }
            None => None,
        };
        let id = runtime.spawn(parent, entity.transform.local(), None, visual)?;
        spawned.insert(entity.id.as_str(), id);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use glam::Vec3;

    use super::*;

    #[test]
    fn authored_parent_transform_reaches_the_child_draw_instance() -> Result<()> {
        let project = Project::read_manifest(br#"{
            "version":1,"title":"Hierarchy","default_scene":"assembly",
            "scenes":[{"id":"assembly","title":"Assembly","background":[0,0,0],
                "geometry":{"type":"entities","entities":[
                    {"id":"child","name":"Child","parent":"root",
                     "transform":{"translation":[1,0,0]},"visual":{"type":"cube"}},
                    {"id":"root","name":"Root",
                     "transform":{"translation":[1,2,0],"rotation_degrees":[0,0,90],"scale":[2,3,1]}}
                ]}
            }]
        }"#.as_slice())?;
        let scene = project.scenes[0]
            .entities()
            .context("missing entity scene")?;
        let mut runtime = Runtime::default();
        spawn(&mut runtime, &project, scene)?;
        runtime.advance_current_pose(Duration::ZERO)?;
        runtime.with_render_world(|world| {
            assert_eq!(world.instances().len(), 1);
            let instance = &world.instances()[0];
            assert_eq!(instance.visual, Visual::Cube);
            let origin = instance.transform.transform_point3(Vec3::ZERO);
            assert!(
                (origin - Vec3::new(1.0, 4.0, 0.0)).length() < 1e-5,
                "{origin}"
            );
        });
        Ok(())
    }
}
