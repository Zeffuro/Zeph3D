use std::{collections::HashMap, fmt::Write, fs::File, io::Read, path::Path};

use anyhow::{Context, Result, ensure};
use glam::{Quat, Vec4};
use zeph_asset::{
    Asset, AssetId, AssetKind, Dependency, DependencyKind, JointTransform, MAX_FILE_BYTES,
    RetargetClipRecipe, SkeletonJoint, SkinAsset, content_hash, encode, read_file,
};

use super::{SceneGraph, clips, rest_transform};
use crate::gltf_source::{self, SourceDocument};

const INCOMPATIBLE: &str =
    "Incompatible skeleton. Export the clips on the target character's rig and try again";
const REST_TOLERANCE: f32 = 0.0001;

pub fn bind_clips(path: &Path, id: &AssetId, target_path: &Path) -> Result<Vec<u8>> {
    bind(path, id, target_path, None)
}

pub fn retarget_clip(
    path: &Path,
    id: &AssetId,
    target_path: &Path,
    recipe_path: &Path,
) -> Result<Vec<u8>> {
    bind(path, id, target_path, Some(recipe_path))
}

fn bind(
    path: &Path,
    id: &AssetId,
    target_path: &Path,
    recipe_path: Option<&Path>,
) -> Result<Vec<u8>> {
    let target_bytes = read_file(target_path)?;
    let target_asset = Asset::decode(&target_bytes)
        .with_context(|| format!("read target animation {}", target_path.display()))?;
    ensure!(
        &target_asset.id != id,
        "Use a new asset ID for the character with the added clips."
    );
    let target = SkinAsset::decode(&target_asset)?;
    let mut origin = String::from(SkinAsset::BOUND_CLIP_PROVENANCE_PREFIX);
    for byte in content_hash(id.as_str().as_bytes()) {
        write!(&mut origin, "{byte:02x}")?;
    }
    let mut dependencies: Vec<_> = target_asset
        .dependencies
        .into_iter()
        .filter(|dependency| dependency.kind == DependencyKind::Asset)
        .collect();
    dependencies.push(provenance(&origin, "target", &target_bytes)?);
    let recipe = recipe_path.map(retarget_recipe).transpose()?;
    if let Some((_, bytes)) = &recipe {
        dependencies.push(provenance(&origin, "retarget", bytes)?);
    }
    let recipe = recipe.as_ref().map(|(recipe, _)| recipe);

    let extension = path.extension();
    let skin = if extension.is_some_and(|ext| ext.eq_ignore_ascii_case("zasset")) {
        let donor_bytes = read_file(path)?;
        let donor_asset = Asset::decode(&donor_bytes)
            .with_context(|| format!("read donor animation {}", path.display()))?;
        ensure!(
            &donor_asset.id != id,
            "Use a different asset ID from the cooked clip donor."
        );
        let donor = SkinAsset::decode(&donor_asset)
            .with_context(|| format!("read donor animation {}", path.display()))?;
        dependencies.push(provenance(&origin, "donor", &donor_bytes)?);
        if let Some(recipe) = recipe {
            append_retargeted(target, &donor, recipe)?
        } else {
            append_cooked(target, &donor)?
        }
    } else {
        ensure!(
            extension.is_some_and(
                |ext| ext.eq_ignore_ascii_case("gltf") || ext.eq_ignore_ascii_case("glb")
            ),
            "Clip donor must end in .gltf, .glb or .zasset"
        );
        ensure!(
            recipe.is_none(),
            "Import the donor as a cooked animation before retargeting. Use zeph-cook anim or import the donor in Assets."
        );
        let source = gltf_source::load_with_origin(path, origin)
            .with_context(|| format!("load clip donor {}", path.display()))?;
        let skin = append_gltf(target, &source)?;
        dependencies.extend(source.dependencies);
        skin
    };
    encode(
        id,
        AssetKind::Animation,
        skin.schema_version(),
        &dependencies,
        &skin.encode_payload(),
    )
}

fn retarget_recipe(path: &Path) -> Result<(RetargetClipRecipe, Vec<u8>)> {
    const LIMIT: u64 = 1024 * 1024;
    let mut bytes = Vec::new();
    File::open(path)
        .with_context(|| format!("open retarget mapping {}", path.display()))?
        .take(LIMIT + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= LIMIT,
        "Retarget mapping exceeds 1 MiB"
    );
    let recipe = serde_json::from_slice(&bytes).context("read retarget mapping")?;
    Ok((recipe, bytes))
}

fn append_retargeted(
    target: SkinAsset,
    donor: &SkinAsset,
    recipe: &RetargetClipRecipe,
) -> Result<SkinAsset> {
    let clip = target.retarget_clip(donor, recipe)?;
    target.with_appended_clips([(recipe.name.clone(), clip)])
}

fn provenance(origin: &str, role: &str, bytes: &[u8]) -> Result<Dependency> {
    Ok(Dependency {
        kind: DependencyKind::Source,
        id: AssetId::parse(format!("{origin}/{role}"))?,
        hash: content_hash(bytes),
    })
}

fn append_cooked(target: SkinAsset, donor: &SkinAsset) -> Result<SkinAsset> {
    let binding = Binding::new(&target)?;
    let mapping = binding.map_cooked(donor).context(INCOMPATIBLE)?;
    ensure!(
        donor
            .clips()
            .iter()
            .any(|clip| clip.tracks.iter().any(|track| !track.is_empty())),
        "The donor contains no clips that animate the target rig."
    );
    let added = donor.clips().iter().enumerate().map(|(index, clip)| {
        let mut clip = clip.clone();
        let mut tracks = vec![Vec::new(); mapping.len()];
        for (&joint, track) in mapping.iter().zip(clip.tracks) {
            tracks[joint] = track;
        }
        clip.tracks = tracks;
        let name = donor
            .clip_name(index)
            .expect("named skeletons have named clips");
        (name.to_owned(), clip)
    });
    target.with_appended_clips(added)
}

fn append_gltf(target: SkinAsset, source: &SourceDocument) -> Result<SkinAsset> {
    let document = &source.model.document;
    let graph = SceneGraph::read(document, true).context(INCOMPATIBLE)?;
    let binding = Binding::new(&target)?;
    let mapping = binding.map_gltf(&graph, document).context(INCOMPATIBLE)?;
    let mut ignored_nodes = vec![false; mapping.len()];
    for node in &graph.order {
        ignored_nodes[node.index()] = node.mesh().is_some() && mapping[node.index()].is_none();
    }
    let mut budget = MAX_FILE_BYTES;
    let (clips, names) = clips::import(
        document,
        &source.buffers,
        target.joints(),
        &mapping,
        &mut budget,
        clips::ImportMode::Bound {
            ignored_nodes: &ignored_nodes,
        },
    )?;
    target.with_appended_clips(names.into_iter().zip(clips))
}

struct Binding<'a> {
    target: &'a SkinAsset,
    by_name: HashMap<&'a str, u16>,
}

impl<'a> Binding<'a> {
    fn new(target: &'a SkinAsset) -> Result<Self> {
        let mut by_name = HashMap::with_capacity(target.joints().len());
        for index in 0..target.joints().len() {
            let name = target.joint_name(index).filter(|name| !name.trim().is_empty())
                .with_context(|| format!("Target joint {index} needs a name. Reimport the character in Assets to refresh its cooked joint names. If the source has unnamed joints, name them and export again."))?;
            ensure!(
                by_name.insert(name, index as u16).is_none(),
                "Target joint name {name:?} is duplicated. Re-export the character with unique joint names."
            );
        }
        Ok(Self { target, by_name })
    }

    fn map_cooked(&self, donor: &SkinAsset) -> Result<Vec<usize>> {
        let mapping = self.map_names(
            (0..donor.joints().len()).map(|index| (index, donor.joint_name(index))),
            donor.joints().len(),
            true,
        )?;
        let mapping: Vec<_> = mapping
            .into_iter()
            .map(|index| usize::from(index.expect("all donor joints were matched")))
            .collect();
        for (&index, joint) in mapping.iter().zip(donor.joints()) {
            let parent = joint
                .parent
                .map(|parent| mapping[usize::from(parent)] as u16);
            self.check_joint(index, parent, joint.rest)?;
        }
        Ok(mapping)
    }

    fn map_gltf(
        &self,
        graph: &SceneGraph<'_>,
        document: &gltf::Document,
    ) -> Result<Vec<Option<u16>>> {
        let included = graph
            .instance
            .as_ref()
            .map(|instance| graph.skin_nodes(&instance.skin))
            .transpose()?;
        let nodes = graph.order.iter().filter(|node| {
            included
                .as_ref()
                .is_none_or(|(included, _)| included[node.index()])
        });
        if let Some((_, count)) = included.as_ref() {
            ensure!(
                nodes.clone().count() == *count,
                "A donor skin joint is outside the selected scene"
            );
        }
        let mapping = self.map_names(
            nodes.clone().map(|node| (node.index(), node.name())),
            graph.parents.len(),
            included.is_some(),
        )?;
        for node in nodes {
            let Some(joint) = mapping[node.index()] else {
                continue;
            };
            let name = node.name().expect("mapped nodes have names");
            let parent = graph.parents[node.index()]
                .map(|index| {
                    mapping[index].with_context(|| {
                        format!("Donor joint {name:?} has a parent outside the matched skeleton")
                    })
                })
                .transpose()?;
            let rest = rest_transform(node, &document.as_json().nodes[node.index()])
                .with_context(|| format!("Donor joint {name:?} local rest transform"))?;
            self.check_joint(usize::from(joint), parent, rest)?;
        }
        Ok(mapping)
    }

    fn map_names<'b>(
        &self,
        nodes: impl Iterator<Item = (usize, Option<&'b str>)>,
        node_count: usize,
        exact: bool,
    ) -> Result<Vec<Option<u16>>> {
        let mut matched = vec![false; self.target.joints().len()];
        let mut mapping = vec![None; node_count];
        for (index, name) in nodes {
            let Some(&joint) = name.and_then(|name| self.by_name.get(name)) else {
                ensure!(
                    !exact,
                    "Donor joint {name:?} (index {index}) is absent from the target"
                );
                continue;
            };
            ensure!(
                !matched[usize::from(joint)],
                "Donor joint name {name:?} is duplicated"
            );
            matched[usize::from(joint)] = true;
            mapping[index] = Some(joint);
        }
        if let Some(missing) = matched.iter().position(|&matched| !matched) {
            anyhow::bail!(
                "Donor is missing target joint {:?} (index {missing})",
                self.target.joint_name(missing)
            );
        }
        Ok(mapping)
    }

    fn check_joint(&self, index: usize, parent: Option<u16>, rest: JointTransform) -> Result<()> {
        let SkeletonJoint {
            parent: expected,
            rest: target_rest,
        } = self.target.joints()[index];
        let name = self
            .target
            .joint_name(index)
            .expect("target joint names were checked");
        ensure!(expected == parent, "Joint {name:?} has a different parent");
        ensure!(
            matches_rest(target_rest, rest),
            "Joint {name:?} has a different local rest transform"
        );
        Ok(())
    }
}

fn matches_rest(target: JointTransform, donor: JointTransform) -> bool {
    let rotation = Quat::from_array(donor.rotation);
    if (rotation.length_squared() - 1.0).abs() > REST_TOLERANCE || !rotation.is_finite() {
        return false;
    }
    let target_rotation =
        Vec4::from_array(Quat::from_array(target.rotation).normalize().to_array());
    let donor_rotation = Vec4::from_array(rotation.normalize().to_array());
    target
        .translation
        .into_iter()
        .zip(donor.translation)
        .all(|(a, b)| (a - b).abs() <= REST_TOLERANCE)
        && target
            .scale
            .into_iter()
            .zip(donor.scale)
            .all(|(a, b)| b.is_finite() && b > 0.0 && (a - b).abs() <= REST_TOLERANCE * a.max(b))
        && (target_rotation - donor_rotation)
            .abs()
            .max_element()
            .min((target_rotation + donor_rotation).abs().max_element())
            <= REST_TOLERANCE
}
