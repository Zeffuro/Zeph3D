mod binding;
mod clips;
mod mesh;

pub use binding::{bind_clips, retarget_clip};

#[cfg(test)]
mod tests;

use std::path::Path;

use anyhow::{Context, Result, ensure};
use glam::{Mat3, Mat4, Vec4};
use gltf::json::accessor::Type;
use zeph_asset::{
    AssetId, AssetKind, JointTransform, MAX_FILE_BYTES, SkeletonJoint, SkinAsset, SkinSurfaces,
    encode,
};

use crate::{
    gltf_material::MaterialCooker,
    gltf_source::SourceDocument,
    preflight::{self, AccessorKind},
};

const MAX_JOINTS: usize = 1024;
const MAX_CLIPS: usize = 256;

pub fn cook(path: &Path, id: &AssetId) -> Result<Vec<u8>> {
    let mut source = crate::gltf_source::load(path, id)?;
    let skin =
        import(&mut source).with_context(|| format!("import skinned glTF {}", path.display()))?;
    encode(
        id,
        AssetKind::Animation,
        skin.schema_version(),
        &source.dependencies,
        &skin.encode_payload(),
    )
}

fn import(source: &mut SourceDocument) -> Result<SkinAsset> {
    let graph = SceneGraph::read(&source.model, false)?;
    let instance = graph
        .instance
        .as_ref()
        .context("selected glTF scene has no skinned mesh")?;
    let skeleton = graph.project(&instance.skin, &source.model, &source.buffers)?;
    let mut budget = MAX_FILE_BYTES;
    reserve_bytes(&mut budget, skeleton.joints.len() * 128)?;
    if skeleton.joint_names.iter().any(Option::is_some) {
        let name_bytes = skeleton
            .joint_names
            .iter()
            .flatten()
            .map(String::len)
            .sum::<usize>();
        reserve_bytes(&mut budget, 1 + skeleton.joint_names.len() + name_bytes)?;
    }
    let mut materials = MaterialCooker::default();
    let geometry = mesh::import(
        instance.meshes.iter().cloned(),
        &source.model,
        &source.buffers,
        &skeleton.skin_slots,
        &mut materials,
        &mut budget,
    )?;
    let (clips, names) = clips::import(
        &source.model,
        &source.buffers,
        &skeleton.joints,
        &skeleton.node_to_joint,
        &mut budget,
        clips::ImportMode::Embedded,
    )?;
    let skin = SkinAsset::new_imported(
        skeleton.joints,
        clips,
        geometry.vertices,
        geometry.indices,
        geometry.material,
        skeleton.inverse_bind,
        names,
    )?
    .with_joint_names(skeleton.joint_names)?;
    if let Some(surfaces) = geometry.surfaces {
        skin.with_surfaces(SkinSurfaces {
            primitives: surfaces.primitives,
            materials: materials.finish(surfaces.slots, source, budget)?,
        })
    } else {
        Ok(skin)
    }
}

struct SceneGraph<'a> {
    order: Vec<gltf::Node<'a>>,
    parents: Vec<Option<usize>>,
    instance: Option<SkinnedMeshes<'a>>,
}

struct SkinnedMeshes<'a> {
    skin: gltf::Skin<'a>,
    meshes: Vec<gltf::Mesh<'a>>,
}

struct Skeleton {
    joints: Vec<SkeletonJoint>,
    joint_names: Vec<Option<String>>,
    inverse_bind: Vec<[[f32; 4]; 4]>,
    node_to_joint: Vec<Option<u16>>,
    skin_slots: Vec<u16>,
}

impl<'a> SceneGraph<'a> {
    fn read(document: &'a gltf::Document, allow_scene_free: bool) -> Result<Self> {
        let scene = document
            .default_scene()
            .or_else(|| document.scenes().next());
        let node_count = document.as_json().nodes.len();
        let mut stack: Vec<_> = if let Some(scene) = &scene {
            scene.nodes().map(|node| (node, None)).collect()
        } else {
            ensure!(allow_scene_free, "glTF contains no scene");
            let mut child_nodes = vec![false; node_count];
            for node in document.nodes() {
                for child in node.children() {
                    child_nodes[child.index()] = true;
                }
            }
            document
                .nodes()
                .filter(|node| !child_nodes[node.index()])
                .map(|node| (node, None))
                .collect()
        };
        let mut order = Vec::new();
        let mut parents = vec![None; node_count];
        let mut visited = vec![false; node_count];
        stack.reverse();
        let mut instance: Option<SkinnedMeshes<'_>> = None;
        while let Some((node, parent)) = stack.pop() {
            let index = node.index();
            ensure!(
                !visited[index],
                "glTF scene contains a cycle or shared node {index}"
            );
            visited[index] = true;
            parents[index] = parent;
            if let Some(skin) = node.skin() {
                let mesh = node
                    .mesh()
                    .context("glTF skin references a node without a mesh")?;
                let skinned = instance.get_or_insert_with(|| SkinnedMeshes {
                    skin: skin.clone(),
                    meshes: Vec::new(),
                });
                ensure!(
                    skinned.skin.index() == skin.index(),
                    "Skinned meshes must share one skin in the selected glTF scene"
                );
                skinned.meshes.push(mesh);
            }
            let start = stack.len();
            stack.extend(node.children().map(|child| (child, Some(index))));
            stack[start..].reverse();
            order.push(node);
        }
        ensure!(
            scene.is_some() || order.len() == node_count,
            "glTF contains a node cycle"
        );
        Ok(Self {
            order,
            parents,
            instance,
        })
    }

    fn skin_nodes(&self, skin: &gltf::Skin<'_>) -> Result<(Vec<bool>, usize)> {
        let count = skin.joints().len();
        ensure!(
            (1..=MAX_JOINTS).contains(&count),
            "invalid glTF skin joint count"
        );
        let mut included = vec![false; self.parents.len()];
        let mut listed = vec![false; self.parents.len()];
        let mut members = 0;
        let declared_root = skin.skeleton().map(|node| node.index());
        for joint in skin.joints() {
            let joint = joint.index();
            ensure!(!listed[joint], "duplicate glTF skin joint node {joint}");
            listed[joint] = true;
            let mut cursor = Some(joint);
            let mut reached_root = declared_root.is_none();
            while let Some(index) = cursor {
                if cursor == declared_root {
                    reached_root = true;
                }
                if !included[index] {
                    included[index] = true;
                    members += 1;
                    ensure!(
                        members <= MAX_JOINTS,
                        "glTF skin including ancestors has too many joints"
                    );
                }
                cursor = self.parents[index];
            }
            ensure!(
                reached_root,
                "glTF skeleton root is outside the ancestry of joint node {joint}"
            );
        }
        Ok((included, members))
    }

    fn project(
        &self,
        skin: &gltf::Skin<'_>,
        document: &gltf::Document,
        buffers: &[Vec<u8>],
    ) -> Result<Skeleton> {
        let (included, members) = self.skin_nodes(skin)?;
        let mut node_to_joint = vec![None; self.parents.len()];
        let mut joints = Vec::with_capacity(members);
        let mut joint_names = Vec::with_capacity(members);
        let mut roots = 0;
        for node in self.order.iter().filter(|node| included[node.index()]) {
            let index = node.index();
            let parent = self.parents[index].map(|parent| {
                node_to_joint[parent].expect("selected ancestors precede descendants")
            });
            roots += usize::from(parent.is_none());
            node_to_joint[index] = Some(joints.len() as u16);
            let rest = rest_transform(node, &document.as_json().nodes[index])
                .with_context(|| format!("glTF skin node {index}"))?;
            joints.push(SkeletonJoint { parent, rest });
            let name = node
                .name()
                .filter(|name| !name.is_empty() && name.len() <= SkinAsset::MAX_JOINT_NAME_BYTES);
            joint_names.push(name.map(str::to_owned));
        }
        ensure!(
            joints.len() == members,
            "glTF skin joint is outside the selected scene"
        );
        ensure!(
            roots == 1,
            "glTF skin joints must share a common hierarchy root"
        );
        let skin_slots: Vec<_> = skin
            .joints()
            .map(|node| node_to_joint[node.index()].expect("all listed joints were imported"))
            .collect();
        let inverse_bind = inverse_bind(skin, document, buffers, joints.len(), &skin_slots)?;
        Ok(Skeleton {
            joints,
            joint_names,
            inverse_bind,
            node_to_joint,
            skin_slots,
        })
    }
}

fn rest_transform(node: &gltf::Node<'_>, json: &gltf::json::scene::Node) -> Result<JointTransform> {
    if let gltf::scene::Transform::Matrix { matrix } = node.transform() {
        ensure!(
            json.translation.is_none() && json.rotation.is_none() && json.scale.is_none(),
            "glTF node cannot define both a matrix and TRS"
        );
        let matrix = Mat4::from_cols_array_2d(&matrix);
        ensure!(
            matrix.is_finite()
                && [
                    matrix.x_axis.w,
                    matrix.y_axis.w,
                    matrix.z_axis.w,
                    matrix.w_axis.w
                ] == [0.0, 0.0, 0.0, 1.0]
                && Mat3::from_mat4(matrix).determinant() > 0.0,
            "glTF joint matrix must be finite, affine and orientation-preserving"
        );
        let (scale, rotation, translation) = matrix.to_scale_rotation_translation();
        let recomposed = Mat4::from_scale_rotation_translation(scale, rotation, translation);
        let matches = |original: Vec4, recomposed: Vec4| {
            (original - recomposed).abs().max_element() <= 0.0001 * original.abs().max_element()
        };
        ensure!(
            matches(matrix.x_axis, recomposed.x_axis)
                && matches(matrix.y_axis, recomposed.y_axis)
                && matches(matrix.z_axis, recomposed.z_axis),
            "glTF joint matrix contains unsupported shear"
        );
        return Ok(JointTransform {
            translation: translation.to_array(),
            rotation: rotation.to_array(),
            scale: scale.to_array(),
        });
    }
    let (translation, rotation, scale) = node.transform().decomposed();
    Ok(JointTransform {
        translation,
        rotation,
        scale,
    })
}

fn inverse_bind(
    skin: &gltf::Skin<'_>,
    document: &gltf::Document,
    buffers: &[Vec<u8>],
    joint_count: usize,
    skin_slots: &[u16],
) -> Result<Vec<[[f32; 4]; 4]>> {
    let mut inverse_bind = vec![Mat4::IDENTITY.to_cols_array_2d(); joint_count];
    if let Some(accessor) = skin.inverse_bind_matrices() {
        let json = document.as_json();
        preflight::bounds(
            json,
            &json.accessors[accessor.index()],
            AccessorKind::Float(Type::Mat4),
        )
        .context("glTF inverse bind matrix accessor")?;
        ensure!(
            accessor.count() >= skin_slots.len(),
            "glTF inverse bind matrix count is shorter than the skin joint count"
        );
        let reader = skin.reader(|buffer| buffers.get(buffer.index()).map(Vec::as_slice));
        let matrices = reader
            .read_inverse_bind_matrices()
            .context("unreadable glTF inverse bind matrices")?;
        for (&joint, matrix) in skin_slots.iter().zip(matrices) {
            inverse_bind[usize::from(joint)] = matrix;
        }
    }
    Ok(inverse_bind)
}

fn reserve_bytes(budget: &mut usize, bytes: usize) -> Result<()> {
    *budget = budget
        .checked_sub(bytes)
        .context("imported glTF skin exceeds the size limit")?;
    Ok(())
}
