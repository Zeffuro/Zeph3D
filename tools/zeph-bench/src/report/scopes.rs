use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

use super::{Distribution, Sample};

#[derive(Default, Deserialize, Eq, PartialEq, Serialize)]
pub(super) struct ScopeDetails {
    #[serde(skip_serializing_if = "Option::is_none")]
    gpu_viewport_scope: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    gpu_lighting_pass_names: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    gpu_lighting_pass_scopes: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cpu_update_scope: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cpu_renderer_prepare_scope: Option<String>,
}

#[derive(Default, Deserialize, Serialize)]
pub(super) struct SampleDetails {
    #[serde(skip_serializing_if = "Option::is_none")]
    frame: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cpu_update_ns: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cpu_scene_prepare_ns: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cpu_renderer_prepare_ns: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    gpu_viewport_ns: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    gpu_lighting_pass_ns: Option<Vec<f64>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    gpu_lighting_pass_active: Option<Vec<bool>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    gpu_visibility_compute_ns: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    gpu_visibility_draw_ns: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    visibility_upload: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cpu_visibility_upload_ns: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cpu_encode_submit_ns: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cpu_timestamp_completion_ns: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    present_complete_interval_ns: Option<u64>,
}

#[derive(Default, Deserialize, Serialize)]
pub(super) struct StageSummary {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    stage_ns: BTreeMap<String, StageDistribution>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    lighting_pass_ns: BTreeMap<String, StageDistribution>,
}

#[derive(Deserialize, Serialize)]
struct StageDistribution {
    count: usize,
    #[serde(flatten)]
    timing: Distribution,
}

impl ScopeDetails {
    pub(super) fn validate(&self, samples: &[Sample], offset: usize) -> Result<()> {
        let names = self.gpu_lighting_pass_names.as_deref().unwrap_or_default();
        let scopes = self.gpu_lighting_pass_scopes.as_deref();
        ensure!(
            names.iter().all(|name| !name.trim().is_empty())
                && names.iter().collect::<BTreeSet<_>>().len() == names.len()
                && scopes.is_none_or(|scopes| {
                    !names.is_empty()
                        && scopes.len() == names.len()
                        && scopes.iter().all(|scope| !scope.trim().is_empty())
                })
                && [
                    self.gpu_viewport_scope.as_deref(),
                    self.cpu_update_scope.as_deref(),
                    self.cpu_renderer_prepare_scope.as_deref(),
                ]
                .into_iter()
                .flatten()
                .all(|scope| !scope.trim().is_empty()),
            "invalid benchmark scope metadata"
        );
        let has_indices = samples.iter().any(|sample| sample.details.frame.is_some());
        for (index, sample) in samples.iter().enumerate() {
            let frame = offset + index;
            let details = &sample.details;
            ensure!(
                !has_indices || details.frame == Some(frame),
                "invalid benchmark frame index at frame {frame}"
            );
            ensure!(
                [
                    details.gpu_viewport_ns,
                    details.gpu_visibility_compute_ns,
                    details.gpu_visibility_draw_ns,
                ]
                .into_iter()
                .flatten()
                .all(valid_duration),
                "invalid scoped GPU time at frame {frame}"
            );
            let passes = details.gpu_lighting_pass_ns.as_deref();
            let active = details.gpu_lighting_pass_active.as_deref();
            ensure!(
                passes.is_none_or(|values| {
                    !names.is_empty()
                        && values.len() == names.len()
                        && values.iter().copied().all(valid_duration)
                        && ((scopes.is_none() && active.is_none())
                            || active.is_some_and(|mask| {
                                mask.len() == names.len()
                                    && values
                                        .iter()
                                        .zip(mask)
                                        .all(|(&ns, &active)| active || ns == 0.0)
                            }))
                }) && (passes.is_some() || active.is_none()),
                "invalid lighting pass samples at frame {frame}"
            );
        }
        Ok(())
    }

    pub(super) fn summarize(&self, samples: &[Sample]) -> StageSummary {
        type Scalar = fn(&SampleDetails) -> Option<f64>;
        let scalars: [(&str, Scalar); 10] = [
            ("cpu_update_ns", |s| s.cpu_update_ns.map(|ns| ns as f64)),
            ("cpu_scene_prepare_ns", |s| {
                s.cpu_scene_prepare_ns.map(|ns| ns as f64)
            }),
            ("cpu_renderer_prepare_ns", |s| {
                s.cpu_renderer_prepare_ns.map(|ns| ns as f64)
            }),
            ("cpu_visibility_upload_ns", |s| {
                s.cpu_visibility_upload_ns.map(|ns| ns as f64)
            }),
            ("cpu_encode_submit_ns", |s| {
                s.cpu_encode_submit_ns.map(|ns| ns as f64)
            }),
            ("cpu_timestamp_completion_ns", |s| {
                s.cpu_timestamp_completion_ns.map(|ns| ns as f64)
            }),
            ("gpu_viewport_ns", |s| s.gpu_viewport_ns),
            ("gpu_visibility_compute_ns", |s| s.gpu_visibility_compute_ns),
            ("gpu_visibility_draw_ns", |s| s.gpu_visibility_draw_ns),
            ("present_complete_interval_ns", |s| {
                s.present_complete_interval_ns.map(|ns| ns as f64)
            }),
        ];
        let stage_ns = scalars
            .into_iter()
            .filter_map(|(name, read)| {
                let values = samples.iter().filter_map(|s| read(&s.details));
                StageDistribution::new(values).map(|summary| (name.to_owned(), summary))
            })
            .collect();
        let lighting_pass_ns = self
            .gpu_lighting_pass_names
            .iter()
            .flatten()
            .enumerate()
            .filter_map(|(index, name)| {
                let values = samples.iter().filter_map(|s| {
                    let ns = s.details.gpu_lighting_pass_ns.as_ref()?[index];
                    // Legacy receipts use positive timestamps as the only evidence of activity.
                    let active = s
                        .details
                        .gpu_lighting_pass_active
                        .as_ref()
                        .map_or(ns > 0.0, |mask| mask[index]);
                    active.then_some(ns)
                });
                StageDistribution::new(values).map(|summary| (name.clone(), summary))
            })
            .collect();
        StageSummary {
            stage_ns,
            lighting_pass_ns,
        }
    }
}

fn valid_duration(ns: f64) -> bool {
    ns.is_finite() && ns >= 0.0
}

impl StageDistribution {
    fn new(values: impl Iterator<Item = f64>) -> Option<Self> {
        let values = values.collect::<Vec<_>>();
        let count = values.len();
        (count != 0).then(|| Self {
            count,
            timing: Distribution::from_samples(values.into_iter()),
        })
    }
}

impl StageSummary {
    pub(super) fn validate(&self, actual: &Self) -> Result<()> {
        for (reported, actual) in [
            (&self.stage_ns, &actual.stage_ns),
            (&self.lighting_pass_ns, &actual.lighting_pass_ns),
        ] {
            ensure!(
                reported.keys().eq(actual.keys()),
                "benchmark timing stages do not match samples"
            );
            for ((name, reported), actual) in reported.iter().zip(actual.values()) {
                ensure!(
                    reported.count == actual.count,
                    "benchmark {name} has an invalid sample count"
                );
                reported.timing.check_percentiles(&actual.timing)?;
            }
        }
        Ok(())
    }
}
