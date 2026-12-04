use std::collections::HashSet;

use anyhow::{Context, Result, ensure};
use zeph_asset::AssetId;
use zeph_rhi::{TextureFormat, TextureHandle, TextureUpload};

use crate::Project;

use super::{
    PreparedTexture, SceneTextureCache, TextureSource, project_texture_requests, texture_source,
};

const MAX_TEXTURES: usize = 16;
const DECODED_BYTES_TARGET: u64 = 64 * 1024 * 1024;

mod prewarm;

enum PreparedSource<'a> {
    Cooked(PreparedTexture),
    Borrowed(TextureUpload<'a>),
}

pub struct PreparedTextureBatch<'a> {
    textures: Vec<PreparedSource<'a>>,
}

impl<'a> PreparedTextureBatch<'a> {
    pub fn new(
        sources: &[TextureSource<'a>],
        force_rgba8: bool,
        supports: impl Fn(TextureFormat) -> bool,
    ) -> Result<Self> {
        Self::with_mip_selection(sources, force_rgba8, supports, |_| 0)
    }

    pub fn with_mip_selection(
        sources: &[TextureSource<'a>],
        force_rgba8: bool,
        supports: impl Fn(TextureFormat) -> bool,
        first_level: impl Fn(&AssetId) -> u32,
    ) -> Result<Self> {
        let textures = sources
            .iter()
            .map(|source| {
                Ok(match source {
                    TextureSource::White => PreparedSource::Borrowed(TextureSource::white_upload()),
                    TextureSource::Environment(map) => {
                        PreparedSource::Borrowed(TextureSource::environment_upload(map))
                    }
                    TextureSource::Generated(upload) => PreparedSource::Borrowed(*upload),
                    TextureSource::Cooked(id, texture) => PreparedSource::Cooked(
                        PreparedTexture::from_mip(texture, first_level(id), force_rgba8, &supports)
                            .with_context(|| format!("prepare cooked texture {id}"))?,
                    ),
                })
            })
            .collect::<Result<_>>()?;
        Ok(Self { textures })
    }

    pub fn uploads(&self) -> Vec<TextureUpload<'_>> {
        self.textures
            .iter()
            .map(|texture| match texture {
                PreparedSource::Cooked(texture) => texture.upload(),
                PreparedSource::Borrowed(upload) => *upload,
            })
            .collect()
    }
}

impl SceneTextureCache {
    pub fn prepare_project_batched<'a>(
        &mut self,
        project: &'a Project,
        upload: impl FnMut(&[TextureSource<'a>]) -> Result<Vec<TextureHandle>>,
    ) -> Result<()> {
        let (assets, white) = project_texture_requests(project);
        let atlas_only = prewarm::atlas_only(project);
        self.prepare_batched(
            project,
            assets.filter(|id| !atlas_only.contains(id)),
            white,
            upload,
        )
    }

    pub(crate) fn prepare_batched<'a>(
        &mut self,
        project: &'a Project,
        assets: impl IntoIterator<Item = &'a AssetId>,
        white: bool,
        mut upload: impl FnMut(&[TextureSource<'a>]) -> Result<Vec<TextureHandle>>,
    ) -> Result<()> {
        let mut queued = HashSet::new();
        let mut ids = Vec::new();
        let mut sources = Vec::new();
        let mut decoded_bytes = 0u64;
        let white = (white && self.white.is_none()).then_some(None);
        for id in assets.into_iter().map(Some).chain(white) {
            let source = if let Some(id) = id {
                if self.handles.contains_key(id) || !queued.insert(id) {
                    continue;
                }
                texture_source(project, id)?
            } else {
                TextureSource::White
            };
            let bytes = estimated_decoded_bytes(source);
            if !sources.is_empty()
                && (sources.len() == MAX_TEXTURES
                    || decoded_bytes.saturating_add(bytes) > DECODED_BYTES_TARGET)
            {
                self.upload_group(&ids, &sources, &mut upload)?;
                ids.clear();
                sources.clear();
                decoded_bytes = 0;
            }
            ids.push(id);
            sources.push(source);
            decoded_bytes = decoded_bytes.saturating_add(bytes);
        }
        self.upload_group(&ids, &sources, &mut upload)
    }

    fn upload_group<'a>(
        &mut self,
        ids: &[Option<&AssetId>],
        sources: &[TextureSource<'a>],
        upload: &mut impl FnMut(&[TextureSource<'a>]) -> Result<Vec<TextureHandle>>,
    ) -> Result<()> {
        if sources.is_empty() {
            return Ok(());
        }
        let handles = upload(sources)
            .with_context(|| format!("upload batch of {} scene textures", sources.len()))?;
        ensure!(
            handles.len() == ids.len(),
            "texture batch returned the wrong number of handles"
        );
        for (id, handle) in ids.iter().zip(handles) {
            if let Some(id) = id {
                self.handles.insert((*id).clone(), handle);
            } else {
                self.white = Some(handle);
            }
        }
        Ok(())
    }
}

fn estimated_decoded_bytes(source: TextureSource<'_>) -> u64 {
    match source {
        TextureSource::White => 4,
        TextureSource::Environment(map) => map.mips().iter().map(|mip| mip.len() as u64).sum(),
        TextureSource::Generated(upload) => upload.mips.iter().map(|mip| mip.len() as u64).sum(),
        TextureSource::Cooked(_, texture) => {
            let [width, height] = texture.dimensions();
            // Even a one-dimensional mip chain fits within twice the base RGBA8 allocation.
            (u64::from(width) * u64::from(height)).saturating_mul(8)
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use zeph_rhi::TextureSlots;

    use super::*;

    #[test]
    fn texture_groups_publish_in_order_and_retry_without_duplicate_uploads() -> Result<()> {
        let project =
            Project::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/showcase"))?;
        let checker = AssetId::parse("texture/checker")?;
        let albedo = AssetId::parse("texture/swatch-base-color")?;
        let assets = [&checker, &checker, &albedo];
        let mut cache = SceneTextureCache::default();
        let mut called = 0;
        let verify_sources = |sources: &[TextureSource<'_>]| {
            assert!(
                matches!(sources, [TextureSource::Cooked(first, _), TextureSource::Cooked(second, _), TextureSource::White] if *first == &checker && *second == &albedo)
            );
        };
        let failed = cache.prepare_batched(&project, assets, true, |sources| {
            verify_sources(sources);
            called += 1;
            anyhow::bail!("simulated texture batch rejection");
        });
        assert!(failed.is_err());
        assert_eq!(called, 1);
        assert_eq!(cache.resident_count(), 0);

        let mut slots = TextureSlots::default();
        let handles = [slots.insert(()), slots.insert(()), slots.insert(())];
        cache.prepare_batched(&project, assets, true, |sources| {
            verify_sources(sources);
            called += 1;
            Ok(handles.to_vec())
        })?;
        assert_eq!(cache.resolve(Some(&checker))?, handles[0]);
        assert_eq!(cache.resolve(Some(&albedo))?, handles[1]);
        assert_eq!(cache.resolve(None)?, handles[2]);
        cache.prepare_batched(&project, assets, true, |_| {
            panic!("resident textures were uploaded again")
        })?;
        assert_eq!(called, 2);
        assert_eq!(cache.resident_count(), 3);
        Ok(())
    }

    #[test]
    fn failed_texture_replacement_keeps_the_previous_binding() -> Result<()> {
        let id = AssetId::parse("texture/surface")?;
        let mut slots = TextureSlots::default();
        let old = slots.insert(());
        let mut cache = SceneTextureCache::default();
        cache.handles.insert(id.clone(), old);

        assert!(
            cache
                .replace_resident(&id, |_| anyhow::bail!("upload failed"))
                .is_err()
        );
        assert_eq!(cache.resolve(Some(&id))?, old);
        let new = slots.insert(());
        cache.replace_resident(&id, |current| {
            assert_eq!(current, old);
            Ok(new)
        })?;
        assert_eq!(cache.resolve(Some(&id))?, new);
        let missing = AssetId::parse("texture/missing")?;
        assert!(
            cache
                .replace_resident(&missing, |_| panic!("unbound upload"))
                .is_err()
        );
        Ok(())
    }
}
