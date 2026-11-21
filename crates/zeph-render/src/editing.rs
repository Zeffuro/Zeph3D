use std::{io::Read, mem, path::Path};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use zeph_asset::AssetId;

use crate::{
    Entity, EntityScene, EntityTransform, EntityVisual, Geometry, Project, Projection, Scene,
    validate_color,
};

mod entities;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "command", rename_all = "snake_case", deny_unknown_fields)]
pub enum EditCommand {
    SetProjectTitle {
        title: String,
    },
    SetDefaultScene {
        scene: String,
    },
    SetSceneTitle {
        scene: String,
        title: String,
    },
    SetSceneBackground {
        scene: String,
        color: [f32; 3],
    },
    SetSceneProjection {
        scene: String,
        projection: CameraProjection,
    },
    CreateEntity {
        scene: String,
        entity: Entity,
    },
    DeleteEntity {
        scene: String,
        entity: String,
    },
    RenameEntity {
        scene: String,
        entity: String,
        name: String,
    },
    SetEntityTransform {
        scene: String,
        entity: String,
        transform: EntityTransform,
    },
    ReparentEntity {
        scene: String,
        entity: String,
        parent: Option<String>,
    },
    SetEntityVisual {
        scene: String,
        entity: String,
        visual: Option<EntityVisual>,
    },
    Undo {},
    Redo {},
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CameraProjection {
    Perspective,
    Isometric,
}

impl From<Projection> for CameraProjection {
    fn from(projection: Projection) -> Self {
        match projection {
            Projection::Perspective => Self::Perspective,
            Projection::Isometric => Self::Isometric,
        }
    }
}

impl From<CameraProjection> for Projection {
    fn from(projection: CameraProjection) -> Self {
        match projection {
            CameraProjection::Perspective => Self::Perspective,
            CameraProjection::Isometric => Self::Isometric,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct ProjectInspection<'a> {
    pub version: u32,
    pub title: &'a str,
    pub default_scene: &'a str,
    pub scenes: Vec<SceneListEntry<'a>>,
    pub assets: Vec<&'a AssetId>,
    pub can_undo: bool,
    pub can_redo: bool,
}

#[derive(Debug, Serialize)]
pub struct SceneListEntry<'a> {
    pub id: &'a str,
    pub title: &'a str,
}

#[derive(Debug, Serialize)]
pub struct SceneInspection<'a> {
    #[serde(flatten)]
    pub scene: &'a Scene,
    pub camera_editable: bool,
    pub assets: Vec<&'a AssetId>,
}

impl SceneInspection<'_> {
    pub fn background(&self) -> [f32; 3] {
        self.scene.background
    }

    pub fn camera_projection(&self) -> Option<CameraProjection> {
        self.camera_editable.then(|| self.scene.projection.into())
    }
}

#[derive(Debug)]
pub struct EditSession {
    project: Project,
    undo: Vec<Change>,
    redo: Vec<Change>,
}

#[derive(Clone, Debug)]
enum Change {
    Command(EditCommand),
    Entities { scene: usize, snapshot: EntityScene },
}

impl Change {
    fn apply(self, project: &mut Project) -> Result<Self> {
        match self {
            Self::Command(command) => apply(project, command),
            Self::Entities { scene, snapshot } => entities::replace(project, scene, snapshot),
        }
    }
}
impl EditSession {
    pub fn load(directory: &Path) -> Result<Self> {
        Ok(Self::new(Project::load(directory)?))
    }

    pub fn read_manifest(reader: impl Read) -> Result<Self> {
        Ok(Self::new(Project::read_manifest(reader)?))
    }

    fn new(project: Project) -> Self {
        Self {
            project,
            undo: Vec::new(),
            redo: Vec::new(),
        }
    }

    pub fn project(&self) -> &Project {
        &self.project
    }

    pub fn inspect(&self) -> ProjectInspection<'_> {
        let project = &self.project;
        let mut assets: Vec<_> = project.asset_ids().collect();
        assets.sort_unstable();
        assets.dedup();
        ProjectInspection {
            version: project.version,
            title: &project.title,
            default_scene: &project.default_scene,
            scenes: project
                .scenes
                .iter()
                .map(|scene| SceneListEntry {
                    id: &scene.id,
                    title: &scene.title,
                })
                .collect(),
            assets,
            can_undo: !self.undo.is_empty(),
            can_redo: !self.redo.is_empty(),
        }
    }

    pub fn inspect_scene(&self, id: &str) -> Result<SceneInspection<'_>> {
        let scene = &self.project.scenes[self.project.scene_index(Some(id))?];
        let mut assets: Vec<_> = scene
            .mesh_ids()
            .chain(
                [
                    scene.texture_id(),
                    scene.skin_id(),
                    scene.audio().map(crate::SceneAudio::asset),
                    scene.script_id(),
                    scene.plugin_id(),
                ]
                .into_iter()
                .flatten(),
            )
            .collect();
        assets.sort_unstable();
        assets.dedup();
        Ok(SceneInspection {
            scene,
            camera_editable: has_camera(scene),
            assets,
        })
    }

    pub fn mesh_assets(&self) -> impl Iterator<Item = &AssetId> {
        let mut assets: Vec<_> = self.project.manifest_mesh_ids.iter().collect();
        assets.sort_unstable();
        assets.into_iter()
    }

    pub fn manifest_json(&self) -> Result<Vec<u8>> {
        let mut bytes = serde_json::to_vec_pretty(&self.project)?;
        bytes.push(b'\n');
        Project::read_manifest(bytes.as_slice()).context("validate serialized project manifest")?;
        Ok(bytes)
    }

    pub fn execute(&mut self, command: EditCommand) -> Result<()> {
        match command {
            EditCommand::Undo {} => {
                let command = self.undo.last().context("nothing to undo")?.clone();
                let inverse = command.apply(&mut self.project)?;
                self.undo.pop();
                self.redo.push(inverse);
            }
            EditCommand::Redo {} => {
                let command = self.redo.last().context("nothing to redo")?.clone();
                let inverse = command.apply(&mut self.project)?;
                self.redo.pop();
                self.undo.push(inverse);
            }
            command => {
                let inverse = apply(&mut self.project, command)?;
                self.undo.push(inverse);
                self.redo.clear();
            }
        }
        Ok(())
    }
}

fn has_camera(scene: &Scene) -> bool {
    !matches!(
        scene.geometry,
        Geometry::Clear { .. }
            | Geometry::Triangle { .. }
            | Geometry::SpriteTiles(_)
            | Geometry::Physics2d(_)
    )
}

fn scene_mut<'a>(project: &'a mut Project, id: &str) -> Result<&'a mut Scene> {
    let index = project.scene_index(Some(id))?;
    Ok(&mut project.scenes[index])
}

fn apply(project: &mut Project, command: EditCommand) -> Result<Change> {
    let inverse = match command {
        EditCommand::SetProjectTitle { title } => {
            ensure!(!title.trim().is_empty(), "project title is empty");
            EditCommand::SetProjectTitle {
                title: mem::replace(&mut project.title, title),
            }
        }
        EditCommand::SetDefaultScene { scene } => {
            project.scene_index(Some(&scene))?;
            EditCommand::SetDefaultScene {
                scene: mem::replace(&mut project.default_scene, scene),
            }
        }
        EditCommand::SetSceneTitle { scene, title } => {
            let target = scene_mut(project, &scene)?;
            ensure!(!title.trim().is_empty(), "scene title is empty");
            EditCommand::SetSceneTitle {
                scene,
                title: mem::replace(&mut target.title, title),
            }
        }
        EditCommand::SetSceneBackground { scene, color } => {
            let target = scene_mut(project, &scene)?;
            validate_color(color)?;
            EditCommand::SetSceneBackground {
                scene,
                color: mem::replace(&mut target.background, color),
            }
        }
        EditCommand::SetSceneProjection { scene, projection } => {
            let target = scene_mut(project, &scene)?;
            ensure!(has_camera(target), "scene {scene:?} has no 3D camera");
            EditCommand::SetSceneProjection {
                scene,
                projection: mem::replace(&mut target.projection, projection.into()).into(),
            }
        }
        command @ (EditCommand::CreateEntity { .. }
        | EditCommand::DeleteEntity { .. }
        | EditCommand::RenameEntity { .. }
        | EditCommand::SetEntityTransform { .. }
        | EditCommand::ReparentEntity { .. }
        | EditCommand::SetEntityVisual { .. }) => return entities::apply(project, command),
        EditCommand::Undo {} | EditCommand::Redo {} => {
            unreachable!("history stores property edits")
        }
    };
    Ok(Change::Command(inverse))
}

#[cfg(test)]
mod tests;
