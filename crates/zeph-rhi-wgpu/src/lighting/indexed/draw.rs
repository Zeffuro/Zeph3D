use zeph_rhi::ResidentVisibilityInstances;

use super::*;

struct DrawPipelines<'a> {
    pair: &'a Pipelines,
    solid: Option<&'a wgpu::RenderPipeline>,
    coverage: Option<&'a wgpu::RenderPipeline>,
    prepass: Option<&'a wgpu::RenderPipeline>,
}

pub(super) fn classify(
    draws: &mut Vec<bool>,
    ends: &[u32],
    resident: &ResidentVisibilityInstances,
) {
    // All camera and shadow selections preserve the source group for each draw.
    let mut bases = resident.bases();
    for (&end, &limit) in ends.iter().zip(resident.group_ends()) {
        let count = bases.partition_point(|&(slot, _)| slot < limit as usize);
        draws.resize(end as usize, count != 0);
        bases = &bases[count..];
    }
}

impl IndexedLighting {
    pub(in crate::lighting) fn draw(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        geometry: &IndexedGeometry<'_>,
        draws: &[Draw],
        stage: MaterialPass<'_>,
        mut submission: Option<&mut IndexedShadeSubmission>,
    ) {
        let instances = match stage {
            MaterialPass::Shadow { far } => geometry.shadow(usize::from(far), false),
            MaterialPass::LocalShadow { face, static_seed } => {
                geometry.shadow(2 + face as usize, static_seed)
            }
            MaterialPass::Shade {
                phase: ShadePhase::Composition,
                ..
            } => return,
            MaterialPass::Surface | MaterialPass::Shade { .. } => geometry.camera,
        };
        if matches!(instances, IndexedCamera::Empty) {
            if let Some(submission) = submission {
                submission.record_empty_camera(draws);
            }
            return;
        }
        let compact_depth =
            self.compact_shadows && matches!(instances, IndexedCamera::Direct { .. });
        if matches!(
            stage,
            MaterialPass::Shadow { .. } | MaterialPass::LocalShadow { .. }
        ) || (compact_depth && self.depth_first && matches!(stage, MaterialPass::Shade { .. }))
        {
            geometry.bind_shadow_mesh(pass);
        } else {
            geometry.bind_mesh(pass);
        }
        if let Some(slots) = instances.slot_stream() {
            pass.set_vertex_buffer(1, slots.slice(..));
        }
        let camera = &self.cameras[camera_variant(instances)];
        let radiance = matches!(
            stage,
            MaterialPass::Shade {
                indexed_radiance: true,
                ..
            }
        );
        if radiance {
            pass.set_bind_group(0, &camera.radiance_scene.as_ref().unwrap().group, &[]);
        }
        if let MaterialPass::LocalShadow { face, .. } = stage {
            let local = self.local.as_ref().unwrap();
            pass.set_bind_group(0, &local.group, &[face * local.stride]);
        }
        match instances {
            IndexedCamera::Indirect { .. } if !radiance => {
                pass.set_bind_group(0, &self.indirect.as_ref().unwrap().group, &[]);
            }
            IndexedCamera::Indirect { .. } => {}
            IndexedCamera::Direct {
                instances, basis, ..
            } => {
                pass.set_vertex_buffer(1, instances.slice(..));
                if let Some(basis) = basis {
                    pass.set_vertex_buffer(2, basis.slice(..));
                }
            }
            IndexedCamera::Empty => unreachable!("checked empty indexed geometry"),
        }
        let select = |variant: usize| {
            let camera = &self.cameras[variant];
            let shades = &self.shading.active().cameras[variant][usize::from(radiance)];
            let shadows = &self.shadows[usize::from(variant == 2)];
            let pair = match stage {
                MaterialPass::Shadow { far } => &shadows[usize::from(far)],
                MaterialPass::LocalShadow { .. } => &shadows[2],
                MaterialPass::Surface => &camera.surface,
                MaterialPass::Shade { ao, .. } => &shades.shades[ao.index()],
            };
            let mut selected = DrawPipelines {
                pair: pair.as_ref().expect("prepared indexed HDR pipelines"),
                solid: None,
                coverage: None,
                prepass: None,
            };
            if let MaterialPass::Shade { ao, .. } = stage {
                selected.solid = shades.solid_shades[ao.index()].as_ref();
                selected.coverage = shades.coverage[usize::from(ao.enabled())].as_ref();
                if self.depth_first {
                    selected.prepass = camera.prepass[usize::from(radiance)][ao.index()].as_ref();
                }
            }
            selected
        };
        let main = select(camera_variant(instances));
        let plain =
            (instances.has_basis() && self.affine_draws.contains(&false)).then(|| select(0));
        let pipelines = |range: usize| match &plain {
            Some(plain) if !self.affine_draws[range] => plain,
            _ => &main,
        };
        let indirect = instances.single_level_arguments();
        if main.prepass.is_some() {
            let mut end = 0;
            let mut active = None;
            let mut bound = false;
            for (range, draw) in draws.iter().copied().enumerate() {
                if range >= end && draw.alpha == AlphaMode::Opaque && instances.has_instances(range)
                {
                    let pipeline = pipelines(range).prepass.unwrap();
                    if active != Some(pipeline) {
                        pass.set_pipeline(pipeline);
                        active = Some(pipeline);
                        if let Some(stats) = &mut submission {
                            stats.pipeline_binds += 1;
                        }
                    }
                    // The depth shader uses the shared layout but reads no material textures.
                    if !bound {
                        bind_material(pass, geometry, draw);
                        bound = true;
                        if let Some(stats) = &mut submission {
                            stats.material_binds += 1;
                        }
                    }
                    let calls = if let Some(args) = indirect {
                        end = range + 1;
                        while end < draws.len() && draws[end].alpha == AlphaMode::Opaque {
                            end += 1;
                        }
                        issue_indirect(pass, args, range, end)
                    } else {
                        instances.draw(pass, range, draw.first_vertex, draw.vertex_count)
                    };
                    if let Some(stats) = &mut submission {
                        stats.record_range(calls);
                        stats.submitted_ranges += end.saturating_sub(range + 1);
                        stats.prepass_draw_calls += calls;
                    }
                }
            }
            if compact_depth {
                geometry.bind_mesh(pass);
            }
        }
        let mut end = 0;
        let mut last_pipeline = None;
        let mut last_material = None;
        for (range, draw) in draws.iter().copied().enumerate() {
            if range < end || draw.alpha == AlphaMode::Blend {
                continue;
            }
            if !instances.has_instances(range) {
                if let Some(submission) = &mut submission {
                    submission.record_range(0);
                }
                continue;
            }
            let pipelines = pipelines(range);
            let masked = &pipelines.pair[usize::from(draw.alpha.is_masked())];
            let pipeline = if draw.is_solid_hdr_material() {
                pipelines.solid.unwrap_or(masked)
            } else if draw.alpha == AlphaMode::Coverage {
                pipelines.coverage.unwrap_or(masked)
            } else {
                masked
            };
            if last_pipeline != Some(pipeline) {
                pass.set_pipeline(pipeline);
                last_pipeline = Some(pipeline);
                last_material = None;
                if let Some(submission) = &mut submission {
                    submission.pipeline_binds += 1;
                }
            }
            let material = draw
                .lighting_material_bindings()
                .expect("indexed HDR material");
            let samples_textures =
                draw.alpha.is_masked() || matches!(stage, MaterialPass::Shade { .. });
            if last_material.is_none() || (samples_textures && last_material != Some(material)) {
                pass.set_bind_group(3, geometry.textures.lighting_material(material), &[]);
                last_material = Some(material);
                if let Some(submission) = &mut submission {
                    submission.material_binds += 1;
                }
            }
            let calls = if let Some(args) = indirect {
                end = range + 1;
                while let Some(next) = draws.get(end) {
                    if draw.alpha != next.alpha
                        || draw.is_solid_hdr_material() != next.is_solid_hdr_material()
                        || (samples_textures && Some(material) != next.lighting_material_bindings())
                    {
                        break;
                    }
                    end += 1;
                }
                issue_indirect(pass, args, range, end)
            } else {
                instances.draw(pass, range, draw.first_vertex, draw.vertex_count)
            };
            if let Some(submission) = &mut submission {
                submission.record_range(calls);
                submission.submitted_ranges += end.saturating_sub(range + 1);
            }
        }
    }
}

fn issue_indirect(
    pass: &mut wgpu::RenderPass<'_>,
    (args, counted): (&wgpu::Buffer, Option<&crate::visibility::counted::Counted>),
    first: usize,
    end: usize,
) -> usize {
    if let Some(counted) = counted {
        return counted.issue(pass, args, first, end);
    }
    let offset = first as u64 * crate::visibility::DRAW_BYTES;
    if end == first + 1 {
        pass.draw_indexed_indirect(args, offset);
    } else {
        pass.multi_draw_indexed_indirect(args, offset, (end - first) as u32);
    }
    1
}

#[cfg(test)]
mod tests {
    use super::*;
    use zeph_rhi::{VisibilityBasis, VisibilityBasisUpdate, VisibilityInstance};

    #[test]
    fn only_groups_with_affine_slots_use_the_extra_stream() -> Result<()> {
        let pose = VisibilityInstance {
            center_half_size: [0.0, 0.0, 0.0, 1.0],
            color: [1.0; 4],
        };
        let rest = ResidentVisibilityInstances::new_partitioned_authored_groups(
            vec![vec![pose], vec![pose; 2], vec![], vec![pose], vec![pose]],
            [2, 4],
        )?;
        let basis = VisibilityBasis::from_columns(glam::Mat3::IDENTITY.to_cols_array_2d())?;
        let updates = [2, 4].map(|slot| VisibilityBasisUpdate {
            slot,
            bounds: pose.center_half_size,
            basis: Some(basis),
        });
        let mixed = rest.with_rest_basis_updates(&updates)?;
        let mut draws = Vec::new();
        classify(&mut draws, &[1, 3, 4, 5, 6], &mixed);
        assert_eq!(draws, [false, true, true, false, false, true]);
        Ok(())
    }
}
