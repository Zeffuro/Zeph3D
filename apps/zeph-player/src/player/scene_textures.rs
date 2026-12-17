use anyhow::Result;
use zeph_render::{Project, SceneFrame, SceneRenderer, SceneTextureCache};
use zeph_rhi::{Extent, Renderer};

use crate::args::Args;
use crate::textures::{TextureBudgetExceeded, residency::Residency, upload_window};

pub(super) struct WindowTextures {
    pub(super) cache: SceneTextureCache,
    residency: Option<Residency>,
    tick: u32,
}

impl WindowTextures {
    pub(super) fn prepare(
        args: &Args,
        project: &Project,
        scene: &SceneRenderer,
        renderer: &mut dyn Renderer,
    ) -> Result<Self> {
        let mut cache = SceneTextureCache::default();
        let residency = if let Some(budget) = args.texture_mip_budget_mib {
            match Self::prepare_budgeted(args, project, scene, renderer, &mut cache, budget) {
                Ok(residency) => residency,
                Err(error) => {
                    if error.is::<TextureBudgetExceeded>() {
                        release_cache(renderer, &mut cache)?;
                    }
                    return Err(error);
                }
            }
        } else {
            let formats = crate::textures::compact(project);
            cache.prepare_project_batched(project, |sources| {
                upload_window(renderer, sources, args.texture_rgba8, &formats)
            })?;
            prepare_scene(args, project, scene, renderer, &mut cache)?;
            None
        };
        Ok(Self {
            cache,
            residency,
            tick: 0,
        })
    }

    pub(super) fn prepare_next(
        &mut self,
        args: &Args,
        project: &Project,
        scene: &SceneRenderer,
        renderer: &mut dyn Renderer,
    ) -> Result<()> {
        prepare_scene(args, project, scene, renderer, &mut self.cache)
    }

    fn prepare_budgeted(
        args: &Args,
        project: &Project,
        scene: &SceneRenderer,
        renderer: &mut dyn Renderer,
        cache: &mut SceneTextureCache,
        budget: u32,
    ) -> Result<Option<Residency>> {
        if scene.texture_mip_candidates(project).is_some() {
            return Residency::prepare(
                scene,
                project,
                renderer,
                cache,
                Some(budget),
                args.texture_rgba8,
            );
        }
        let limit = u64::from(budget) * 1024 * 1024;
        let bytes =
            Residency::prepare_full(scene, project, renderer, cache, limit, args.texture_rgba8)?;
        let id = &project.scenes[scene.scene_index()].id;
        println!(
            "Texture mip budget: {id} uses {bytes} bytes of full-resolution textures (limit {limit} bytes)"
        );
        Ok(None)
    }

    pub(super) fn update(
        &mut self,
        frame: &SceneFrame<'_>,
        extent: Extent,
        renderer: &mut dyn Renderer,
    ) -> Result<()> {
        if let Some(residency) = &mut self.residency {
            residency.update(frame, extent, self.tick, renderer, &mut self.cache)?;
            self.tick = self.tick.saturating_add(1);
        }
        Ok(())
    }

    pub(super) fn finish(&mut self, renderer: &mut dyn Renderer) -> Result<()> {
        if let Some(residency) = &mut self.residency {
            residency.cancel_pending(renderer)?;
            residency.report();
        }
        Ok(())
    }

    pub(super) fn release(&mut self, renderer: &mut dyn Renderer) -> Result<()> {
        self.finish(renderer)?;
        release_cache(renderer, &mut self.cache)
    }
}

fn prepare_scene(
    args: &Args,
    project: &Project,
    scene: &SceneRenderer,
    renderer: &mut dyn Renderer,
    cache: &mut SceneTextureCache,
) -> Result<()> {
    let formats = crate::textures::compact(project);
    scene.prepare_textures_batched(project, cache, |sources| {
        upload_window(renderer, sources, args.texture_rgba8, &formats)
    })?;
    for atlas in cache.drain_retired_material_atlases() {
        renderer.unload_texture(atlas)?;
    }
    Ok(())
}

fn release_cache(renderer: &mut dyn Renderer, cache: &mut SceneTextureCache) -> Result<()> {
    renderer.wait_for_texture_work()?;
    for texture in cache.drain() {
        renderer.unload_texture(texture)?;
    }
    Ok(())
}
