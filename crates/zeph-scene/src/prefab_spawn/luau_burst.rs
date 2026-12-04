use std::{collections::HashMap, sync::OnceLock};

use anyhow::Result;
use rayon::prelude::*;
use zeph_luau::Script;

use super::{Request, ScriptRecipe, Template};

const MIN_PARALLEL_COPIES: usize = 4;
const MAX_WORKERS: usize = 8;

type Slot = (usize, usize);

#[derive(Default)]
pub(super) struct PreparedLuau(HashMap<Slot, Result<Script>>);

impl PreparedLuau {
    pub(super) fn prepare(templates: &[Template], requests: &[Request]) -> Self {
        let mut jobs = Vec::new();
        for (request_index, request) in requests.iter().enumerate() {
            let Request::Spawn { template, .. } = request else {
                continue;
            };
            for (member_index, member) in templates[*template].scripts.members.iter().enumerate() {
                match &member.recipe {
                    ScriptRecipe::Luau(recipe) => {
                        jobs.push(((request_index, member_index), recipe))
                    }
                    #[cfg(feature = "wasm")]
                    ScriptRecipe::Wasm(_) => {}
                }
            }
        }
        if jobs.len() < MIN_PARALLEL_COPIES {
            return Self::default();
        }
        let Some(pool) = workers() else {
            return Self::default();
        };
        // Only the isolated VM bootstrap runs here. Reference binding and commit stay in order.
        Self(pool.install(|| {
            jobs.into_par_iter()
                .map(|(slot, recipe)| (slot, recipe.instantiate()))
                .collect()
        }))
    }

    pub(super) fn take(&mut self, slot: Slot) -> Option<Result<Script>> {
        self.0.remove(&slot)
    }
}

pub(crate) fn prepare_luau_workers() {
    let _ = workers();
}

fn workers() -> Option<&'static rayon::ThreadPool> {
    static POOL: OnceLock<Option<rayon::ThreadPool>> = OnceLock::new();
    POOL.get_or_init(|| {
        let count = std::thread::available_parallelism()
            .ok()?
            .get()
            .min(MAX_WORKERS);
        if count <= 1 {
            return None;
        }
        rayon::ThreadPoolBuilder::new()
            .num_threads(count)
            .thread_name(|index| format!("zeph-luau-{index}"))
            .build()
            .ok()
    })
    .as_ref()
}
