use serde::Serialize;
use zeph_asset::is_shared_gltf_texture_id;

use super::{
    AssetId, DependencyKind, Index, IndexedFile, Match, Path, PathBuf, legacy_gltf_input,
    source::{self, GltfInput},
};

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(in super::super) enum DependencyState {
    Current,
    Bundled,
    Snapshot,
    Missing,
    Changed,
    Invalid,
    Ambiguous,
}

impl DependencyState {
    pub fn label(self) -> &'static str {
        match self {
            Self::Current => "Current",
            Self::Bundled => "Bundled with Zeph3D",
            Self::Snapshot => "Recorded import snapshot",
            Self::Missing => "Missing",
            Self::Changed => "Changed",
            Self::Invalid => "Invalid",
            Self::Ambiguous => "Ambiguous",
        }
    }

    pub fn needs_attention(self) -> bool {
        !matches!(self, Self::Current | Self::Bundled | Self::Snapshot)
    }
}

#[derive(Serialize)]
pub(in super::super) struct DependencyDetail<'a> {
    pub id: &'a AssetId,
    pub source: bool,
    pub state: DependencyState,
    pub path: Option<PathBuf>,
}

pub(in super::super) struct DependencyRow<'a> {
    pub detail: DependencyDetail<'a>,
    pub role: DependencyRole,
    pub target: Option<usize>,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(in super::super) enum DependencyRole {
    PrimarySource,
    GltfBuffer,
    GltfImage,
    GltfBufferAndImage,
    GeneratedMaterialTexture,
    Source,
    Cooked,
}

impl DependencyRole {
    pub fn label(self) -> &'static str {
        match self {
            Self::PrimarySource => "Primary import source",
            Self::GltfBuffer => "External glTF buffer",
            Self::GltfImage => "External glTF image",
            Self::GltfBufferAndImage => "External glTF buffer and image",
            Self::GeneratedMaterialTexture => "Generated material texture",
            Self::Source => "Source dependency",
            Self::Cooked => "Cooked dependency",
        }
    }
}

impl Index {
    pub(super) fn resolved_details<'a>(
        &'a self,
        file: &'a IndexedFile,
        primary: Option<(usize, Match)>,
    ) -> impl Iterator<Item = (DependencyDetail<'a>, Option<usize>)> {
        let bundled_atlas = file.is_bundled_atlas();
        file.dependencies.iter().map(move |dependency| {
            let (target, expected_path, state) =
                if dependency.kind == DependencyKind::Source && bundled_atlas {
                    (None, None, DependencyState::Bundled)
                } else if file.kind == super::BrowserKind::Animation
                    && dependency.kind == DependencyKind::Source
                    && dependency
                        .id
                        .as_str()
                        .starts_with(zeph_asset::SkinAsset::BOUND_CLIP_PROVENANCE_PREFIX)
                {
                    (None, None, DependencyState::Snapshot)
                } else {
                    self.resolve(file, dependency, primary)
                };
            let detail = DependencyDetail {
                id: &dependency.id,
                source: dependency.kind == DependencyKind::Source,
                state,
                path: expected_path.or_else(|| target.map(|row| self.files[row].path.clone())),
            };
            (detail, target)
        })
    }

    pub(super) fn explain_dependencies<'a>(
        &'a self,
        file: &'a IndexedFile,
    ) -> impl Iterator<Item = DependencyRow<'a>> {
        let primary = self.primary(file);
        let gltf_paths = match primary {
            Some((_, Match::Found(row))) => self.files[row].gltf_paths.as_slice(),
            _ => &[],
        };
        self.resolved_details(file, primary)
            .enumerate()
            .map(move |(number, (detail, target))| {
                let role = if !detail.source {
                    if is_shared_gltf_texture_id(detail.id) {
                        DependencyRole::GeneratedMaterialTexture
                    } else {
                        DependencyRole::Cooked
                    }
                } else if primary.is_some_and(|(index, _)| index == number) {
                    DependencyRole::PrimarySource
                } else if let Some(input) = legacy_gltf_input(file, &file.dependencies[number]) {
                    match input {
                        GltfInput::Buffer(_) => DependencyRole::GltfBuffer,
                        GltfInput::Image(_) => DependencyRole::GltfImage,
                    }
                } else {
                    gltf_path_role(gltf_paths, &detail, target).unwrap_or(DependencyRole::Source)
                };
                DependencyRow {
                    detail,
                    role,
                    target,
                }
            })
    }
}

fn gltf_path_role(
    paths: &[(GltfInput, PathBuf)],
    detail: &DependencyDetail<'_>,
    target: Option<usize>,
) -> Option<DependencyRole> {
    if paths.is_empty() {
        return None;
    }
    let path = detail.path.as_deref()?;
    role_at_path(paths, path).or_else(|| {
        target?;
        let recorded = source::decode_path(detail.id)?;
        role_at_path(paths, &recorded)
    })
}

fn role_at_path(paths: &[(GltfInput, PathBuf)], path: &Path) -> Option<DependencyRole> {
    let mut buffer = false;
    let mut image = false;
    for (kind, _) in paths.iter().filter(|(_, input_path)| input_path == path) {
        match kind {
            GltfInput::Buffer(_) => buffer = true,
            GltfInput::Image(_) => image = true,
        }
    }
    match (buffer, image) {
        (true, true) => Some(DependencyRole::GltfBufferAndImage),
        (true, false) => Some(DependencyRole::GltfBuffer),
        (false, true) => Some(DependencyRole::GltfImage),
        (false, false) => None,
    }
}
