use std::{
    collections::VecDeque,
    fmt,
    sync::{Arc, Mutex, MutexGuard},
};

use anyhow::{Result, anyhow};
use zeph_scene::EntityWasmModule;

const MAX_MODULES: usize = 8;
const MAX_RETAINED_BYTES: usize = 2 * 1024 * 1024;

#[derive(Default)]
pub(super) struct ModuleCache(Mutex<VecDeque<Entry>>);

struct Entry {
    source: Box<[u8]>,
    module: Arc<EntityWasmModule>,
    bytes: usize,
}

impl fmt::Debug for ModuleCache {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("ModuleCache").finish_non_exhaustive()
    }
}

impl ModuleCache {
    pub(super) fn compile(&self, source: &[u8]) -> Result<Arc<EntityWasmModule>> {
        if let Some(module) = find(&mut *self.entries()?, source) {
            return Ok(module);
        }

        // Compilation can run while other scene builds reuse the retained modules.
        let module = Arc::new(EntityWasmModule::compile(source)?);
        let bytes = module.compiled_image_bytes().saturating_add(source.len());
        if bytes > MAX_RETAINED_BYTES {
            return Ok(module);
        }

        let mut entries = self.entries()?;
        if let Some(existing) = find(&mut entries, source) {
            return Ok(existing);
        }
        let mut used = entries.iter().map(|entry| entry.bytes).sum::<usize>();
        while entries.len() >= MAX_MODULES || used + bytes > MAX_RETAINED_BYTES {
            used -= entries.pop_front().expect("over-budget cache").bytes;
        }
        entries.push_back(Entry {
            source: source.into(),
            module: Arc::clone(&module),
            bytes,
        });
        Ok(module)
    }

    fn entries(&self) -> Result<MutexGuard<'_, VecDeque<Entry>>> {
        self.0
            .lock()
            .map_err(|_| anyhow!("Wasm module cache lock failed"))
    }
}

fn find(entries: &mut VecDeque<Entry>, bytes: &[u8]) -> Option<Arc<EntityWasmModule>> {
    let index = entries
        .iter()
        .position(|entry| entry.source.as_ref() == bytes)?;
    let entry = entries.remove(index).expect("matching cache entry");
    let module = Arc::clone(&entry.module);
    entries.push_back(entry);
    Some(module)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wasm_module_cache_reuses_bytes_and_evicts_the_oldest_unused_entry() -> Result<()> {
        let cache = ModuleCache::default();
        let source = |name| [0, b'a', b's', b'm', 1, 0, 0, 0, 0, 2, 1, name];
        let first = cache.compile(&source(b'a'))?;
        let second = cache.compile(&source(b'b'))?;
        assert!(!Arc::ptr_eq(&first, &second));
        for name in b'c'..b'i' {
            cache.compile(&source(name))?;
        }
        assert!(Arc::ptr_eq(&first, &cache.compile(&source(b'a'))?));
        cache.compile(&source(b'i'))?;
        assert!(Arc::ptr_eq(&first, &cache.compile(&source(b'a'))?));
        assert!(!Arc::ptr_eq(&second, &cache.compile(&source(b'b'))?));
        assert_eq!(cache.entries()?.len(), MAX_MODULES);
        Ok(())
    }
}
