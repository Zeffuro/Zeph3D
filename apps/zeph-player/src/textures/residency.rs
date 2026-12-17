use std::{collections::BTreeMap, ops::RangeInclusive, time::Instant};

use anyhow::{Context, Result, ensure};
use zeph_asset::{AssetId, Texture};
use zeph_render::{
    IndexedTextureDemand, Project, SceneFrame, SceneRenderer, SceneTextureCache, TextureSource,
};
use zeph_rhi::{Extent, Renderer, TextureFormat, TextureHandle};

use super::TextureBudgetExceeded;

mod pending;
mod target;
use pending::Preparation;
use target::Target;

const DEMAND_INTERVAL: u32 = 8;
const PROMOTE_PIXELS: f32 = 512.0;
const RESIDENT_BIAS: f32 = 1.25;

struct Entry {
    texture: Texture,
    full_mips: Payload,
    reduced_mips: Payload,
    full: bool,
    demand: f32,
}

impl Entry {
    fn payload(&self, full: bool) -> Payload {
        if full {
            self.full_mips
        } else {
            self.reduced_mips
        }
    }
}

#[derive(Clone, Copy)]
struct Payload {
    format: TextureFormat,
    bytes: u64,
}

struct Replacement {
    id: AssetId,
    promote: bool,
    old_bytes: u64,
    next: Payload,
    requested: u32,
    stage: Stage,
}

enum Stage {
    Preparing(Preparation),
    Uploading,
}

pub(crate) struct Residency {
    entries: BTreeMap<AssetId, Entry>,
    demand: IndexedTextureDemand,
    budget: u64,
    steady_limit: u64,
    minimum: u64,
    resident: u64,
    peak: u64,
    promotions: u32,
    evictions: u32,
    pending: Option<Replacement>,
}

impl Residency {
    pub fn prepare(
        scene: &SceneRenderer,
        project: &Project,
        target: &mut (impl Target + ?Sized),
        cache: &mut SceneTextureCache,
        budget_mib: Option<u32>,
        force_rgba8: bool,
    ) -> Result<Option<Self>> {
        let Some(budget_mib) = budget_mib else {
            Self::prepare_full(scene, project, target, cache, u64::MAX, force_rgba8)?;
            return Ok(None);
        };
        ensure!(
            cache.resident_count() == 0,
            "texture mip budgeting requires an empty scene texture cache"
        );
        ensure!(
            target.anti_aliasing() == zeph_rhi::AntiAliasing::Off,
            "texture mip budgeting requires AA off"
        );
        let candidates = scene.texture_mip_candidates(project)
            .context("texture mip budgeting requires an authored indexed HDR scene without radiance cascades")?;
        let formats = super::compact(project);
        let entries: BTreeMap<_, _> = project
            .texture_assets()
            .filter(|(id, texture)| {
                candidates.contains(id) && texture.dimensions().into_iter().max().unwrap() > 1024
            })
            .filter_map(|(id, texture)| {
                let layout = |first_level| {
                    let (format, bytes) = super::blocks::layout(
                        texture,
                        first_level,
                        formats.get(id).copied(),
                        force_rgba8,
                        |format| target.supports_texture_format(format),
                    )?;
                    Some(Payload { format, bytes })
                };
                let full_mips = layout(0)?;
                let reduced_mips = layout(1)?;
                if reduced_mips.bytes >= full_mips.bytes {
                    return None;
                }
                Some((
                    id.clone(),
                    Entry {
                        texture: texture.clone(),
                        full_mips,
                        reduced_mips,
                        full: false,
                        demand: 0.0,
                    },
                ))
            })
            .collect();
        let headroom = entries
            .values()
            .map(|entry| entry.full_mips.bytes)
            .max()
            .unwrap_or(0);
        let demand = scene.prepare_indexed_texture_demand(project, &entries.keys().collect())?;
        let budget = u64::from(budget_mib) * 1024 * 1024;
        let steady_limit = budget.checked_sub(headroom).ok_or(TextureBudgetExceeded {
            needed: headroom,
            remaining: budget,
        })?;
        let mut minimum = 0;
        scene.prepare_textures_batched(project, cache, |sources| {
            let (handles, bytes) = upload_selected(
                target,
                sources,
                force_rgba8,
                |id| {
                    (
                        u32::from(entries.contains_key(id)),
                        formats.get(id).copied(),
                    )
                },
                0..=steady_limit - minimum,
            )?;
            minimum += bytes;
            Ok(handles)
        })?;
        println!(
            "Texture mip budget: {budget} bytes, coarse and pinned {minimum} bytes, replacement headroom {headroom} bytes, {} candidates",
            entries.len()
        );
        Ok(Some(Self {
            entries,
            demand,
            budget,
            steady_limit,
            minimum,
            resident: minimum,
            peak: minimum,
            promotions: 0,
            evictions: 0,
            pending: None,
        }))
    }

    pub fn prepare_full(
        scene: &SceneRenderer,
        project: &Project,
        target: &mut (impl Target + ?Sized),
        cache: &mut SceneTextureCache,
        limit: u64,
        force_rgba8: bool,
    ) -> Result<u64> {
        let formats = super::compact(project);
        let mut total = 0;
        scene.prepare_textures_batched(project, cache, |sources| {
            let (handles, bytes) = upload_selected(
                target,
                sources,
                force_rgba8,
                |id| (0, formats.get(id).copied()),
                0..=limit - total,
            )?;
            total += bytes;
            Ok(handles)
        })?;
        Ok(total)
    }

    pub fn cancel_pending(&mut self, target: &mut dyn Renderer) -> Result<()> {
        if let Some(pending) = self.pending.take() {
            let phase = match pending.stage {
                Stage::Preparing(preparation) => {
                    drop(preparation);
                    "preparing"
                }
                Stage::Uploading => {
                    target.discard_texture_upload()?;
                    "uploading"
                }
            };
            println!("Texture mip canceled {} while {phase}", pending.id);
        }
        Ok(())
    }

    pub fn update(
        &mut self,
        frame: &SceneFrame<'_>,
        extent: Extent,
        tick: u32,
        target: &mut (impl Target + ?Sized),
        cache: &mut SceneTextureCache,
    ) -> Result<()> {
        if self.entries.is_empty() {
            return Ok(());
        }
        let sample_demand = tick.is_multiple_of(DEMAND_INTERVAL);
        if sample_demand {
            for entry in self.entries.values_mut() {
                entry.demand = 0.0;
            }
            frame.indexed_texture_demand(extent, &mut self.demand, |id, pixels| {
                if let Some(entry) = self.entries.get_mut(id) {
                    entry.demand = entry.demand.max(pixels);
                }
            })?;
        }
        if let Some(mut replacement) = self.pending.take() {
            if !self.poll_replacement(&mut replacement, tick, target, cache)? {
                self.pending = Some(replacement);
            }
        } else if sample_demand && let Some((id, promote)) = self.next_change() {
            if tick == 0 {
                self.replace_initial(&id, promote, target, cache)?;
            } else {
                self.request(id, promote, tick)?;
            }
        }
        Ok(())
    }

    fn request(&mut self, id: AssetId, promote: bool, tick: u32) -> Result<()> {
        let (old_bytes, next, _) = self.replacement_sizes(&id, promote)?;
        let texture = self.entries[&id].texture.clone();
        let preparation =
            Preparation::start(texture, u32::from(!promote), next.format, next.bytes)?;
        println!(
            "Texture mip request {tick}: {} {id}, {} bytes",
            action(promote),
            next.bytes
        );
        self.pending = Some(Replacement {
            id,
            promote,
            old_bytes,
            next,
            requested: tick,
            stage: Stage::Preparing(preparation),
        });
        Ok(())
    }

    fn poll_replacement(
        &mut self,
        replacement: &mut Replacement,
        tick: u32,
        target: &mut (impl Target + ?Sized),
        cache: &mut SceneTextureCache,
    ) -> Result<bool> {
        let id = &replacement.id;
        let current = || self.desired_full().contains(&id) == replacement.promote;
        let peak = self.resident + replacement.next.bytes;
        match &mut replacement.stage {
            Stage::Preparing(preparation) => {
                let Some((upload, elapsed_us)) = preparation.poll()? else {
                    return Ok(false);
                };
                if !current() {
                    println!(
                        "Texture mip discard {tick}: {id}, requested at {} before upload",
                        replacement.requested
                    );
                    return Ok(true);
                }
                let bytes = upload.mips.iter().map(|mip| mip.len() as u64).sum::<u64>();
                ensure!(
                    upload.format == replacement.next.format
                        && bytes == replacement.next.bytes
                        && peak <= self.budget
                        && peak - replacement.old_bytes <= self.steady_limit,
                    "texture replacement payload differs from its reserved budget"
                );
                let start = Instant::now();
                target.begin_texture_upload(upload)?;
                self.peak = self.peak.max(peak);
                replacement.stage = Stage::Uploading;
                let cpu = start.elapsed().as_micros();
                println!(
                    "Texture mip submit {tick}: {id}, requested at {}, swap peak {peak} bytes, prepare {elapsed_us} us, dispatch CPU {cpu} us",
                    replacement.requested
                );
                Ok(false)
            }
            Stage::Uploading => {
                let start = Instant::now();
                let Some(handle) = target.poll_texture_upload()? else {
                    return Ok(false);
                };
                if current() {
                    publish_texture(target, cache, id, handle)?;
                    self.record_change(
                        id,
                        replacement.promote,
                        tick,
                        peak,
                        replacement.old_bytes,
                        start,
                    );
                } else {
                    target.unload_texture(handle)?;
                    println!(
                        "Texture mip discard {tick}: {id}, requested at {} after upload",
                        replacement.requested
                    );
                }
                Ok(true)
            }
        }
    }

    fn desired_full(&self) -> Vec<&AssetId> {
        let mut ranked: Vec<_> = self
            .entries
            .iter()
            .map(|(id, entry)| {
                (
                    id,
                    entry,
                    entry.demand * if entry.full { RESIDENT_BIAS } else { 1.0 },
                )
            })
            .filter(|(_, _, priority)| *priority >= PROMOTE_PIXELS)
            .collect();
        ranked.sort_unstable_by(|(id, _, left), (other_id, _, right)| {
            right.total_cmp(left).then_with(|| id.cmp(other_id))
        });
        let mut remaining = self.steady_limit - self.minimum;
        ranked
            .into_iter()
            .filter_map(|(id, entry, _)| {
                let delta = entry.full_mips.bytes - entry.reduced_mips.bytes;
                if delta > remaining {
                    return None;
                }
                remaining -= delta;
                Some(id)
            })
            .collect()
    }

    fn next_change(&self) -> Option<(AssetId, bool)> {
        let desired = self.desired_full();
        let demote = self
            .entries
            .iter()
            .filter(|(id, entry)| entry.full && !desired.contains(id))
            .min_by(|(_, a), (_, b)| a.demand.total_cmp(&b.demand));
        if let Some((id, _)) = demote {
            return Some((id.clone(), false));
        }
        desired
            .into_iter()
            .find(|&id| !self.entries[id].full)
            .map(|id| (id.clone(), true))
    }

    fn replacement_sizes(&self, id: &AssetId, promote: bool) -> Result<(u64, Payload, u64)> {
        let entry = self.entries.get(id).context("missing planned texture")?;
        let old_bytes = entry.payload(!promote).bytes;
        let next = entry.payload(promote);
        let peak = self.resident + next.bytes;
        ensure!(
            peak <= self.budget && peak - old_bytes <= self.steady_limit,
            "texture replacement exceeds the payload budget"
        );
        Ok((old_bytes, next, peak))
    }

    fn replace_initial(
        &mut self,
        id: &AssetId,
        promote: bool,
        target: &mut (impl Target + ?Sized),
        cache: &mut SceneTextureCache,
    ) -> Result<()> {
        let (old_bytes, next, peak) = self.replacement_sizes(id, promote)?;
        let start = Instant::now();
        let (handles, _) = upload_selected(
            target,
            &[TextureSource::Cooked(id, &self.entries[id].texture)],
            next.format.block_extent() == 1,
            |_| (u32::from(!promote), Some(next.format)),
            next.bytes..=next.bytes,
        )?;
        let [handle] = handles.as_slice() else {
            for handle in handles {
                target.unload_texture(handle)?;
            }
            anyhow::bail!("unexpected texture replacement handle count");
        };
        publish_texture(target, cache, id, *handle)?;
        self.record_change(id, promote, 0, peak, old_bytes, start);
        Ok(())
    }

    fn record_change(
        &mut self,
        id: &AssetId,
        promote: bool,
        tick: u32,
        peak: u64,
        old_bytes: u64,
        start: Instant,
    ) {
        self.entries.get_mut(id).unwrap().full = promote;
        self.resident = peak - old_bytes;
        self.peak = self.peak.max(peak);
        if promote {
            self.promotions += 1;
        } else {
            self.evictions += 1;
        }
        let elapsed = start.elapsed().as_micros();
        let action = action(promote);
        println!(
            "Texture mip tick {tick}: {action} {id}, resident {} bytes, swap peak {peak} bytes, CPU {elapsed} us",
            self.resident
        );
    }

    pub fn report(&self) {
        println!(
            "Texture mip result: {} promotions, {} evictions, peak {} bytes, final {} bytes, budget {} bytes",
            self.promotions, self.evictions, self.peak, self.resident, self.budget
        );
    }
}

fn action(promote: bool) -> &'static str {
    if promote { "promote" } else { "evict" }
}

fn upload_selected(
    target: &mut (impl Target + ?Sized),
    sources: &[TextureSource<'_>],
    force_rgba8: bool,
    first_level: impl Fn(&AssetId) -> (u32, Option<TextureFormat>),
    allowed_bytes: RangeInclusive<u64>,
) -> Result<(Vec<TextureHandle>, u64)> {
    super::upload(
        target,
        sources,
        force_rgba8,
        Target::supports_texture_format,
        Target::upload_textures,
        first_level,
        allowed_bytes,
    )
}

fn publish_texture(
    target: &mut (impl Target + ?Sized),
    cache: &mut SceneTextureCache,
    id: &AssetId,
    new: TextureHandle,
) -> Result<()> {
    if let Err(error) = cache.replace_resident(id, |old| {
        target.retire_texture(old)?;
        Ok(new)
    }) {
        target
            .unload_texture(new)
            .with_context(|| format!("discard replacement after retirement failed: {error:#}"))?;
        return Err(error);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use zeph_asset::Asset;

    use super::*;

    #[test]
    fn texture_budget_releases_a_slot_before_promoting_a_new_winner() -> Result<()> {
        let asset = Asset::decode(include_bytes!(
            "../../../../projects/showcase/assets/texture/checker.zasset"
        ))?;
        let texture = Texture::decode(&asset)?;
        let low = AssetId::parse("texture/low")?;
        let strong = AssetId::parse("texture/strong")?;
        let entry = |full, demand| Entry {
            texture: texture.clone(),
            full_mips: Payload {
                format: TextureFormat::Rgba8Srgb,
                bytes: 4,
            },
            reduced_mips: Payload {
                format: TextureFormat::Rgba8Srgb,
                bytes: 1,
            },
            full,
            demand,
        };
        let mut residency = Residency {
            demand: IndexedTextureDemand::default(),
            entries: BTreeMap::from([
                (low.clone(), entry(true, 500.0)),
                (strong.clone(), entry(false, 600.0)),
            ]),
            budget: 13,
            steady_limit: 9,
            minimum: 6,
            resident: 9,
            peak: 9,
            promotions: 0,
            evictions: 0,
            pending: None,
        };
        assert_eq!(residency.next_change(), None);
        residency.entries.get_mut(&strong).unwrap().demand = 900.0;
        assert_eq!(residency.next_change(), Some((low.clone(), false)));
        residency.entries.get_mut(&low).unwrap().full = false;
        assert_eq!(residency.next_change(), Some((strong.clone(), true)));
        residency.entries.get_mut(&strong).unwrap().full = true;
        residency.entries.get_mut(&strong).unwrap().demand = 0.0;
        assert_eq!(residency.next_change(), Some((strong.clone(), false)));

        residency.minimum = 3;
        residency.entries.get_mut(&strong).unwrap().full = false;
        residency.entries.get_mut(&low).unwrap().demand = 800.0;
        assert_eq!(residency.next_change(), Some((low.clone(), true)));
        residency.entries.get_mut(&strong).unwrap().demand = 1_000.0;
        assert_eq!(residency.next_change(), Some((strong.clone(), true)));
        assert_eq!(residency.desired_full(), vec![&strong, &low]);
        Ok(())
    }
}
