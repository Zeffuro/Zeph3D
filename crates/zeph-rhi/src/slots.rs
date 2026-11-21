use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) struct SlotKey {
    owner: u64,
    index: usize,
    generation: u64,
}

struct Slot<T> {
    generation: u64,
    value: Option<T>,
}

pub(crate) struct Slots<T> {
    owner: u64,
    slots: Vec<Slot<T>>,
    free: Vec<usize>,
}

impl<T> Default for Slots<T> {
    fn default() -> Self {
        static NEXT_OWNER: AtomicU64 = AtomicU64::new(0);
        let owner = NEXT_OWNER
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
            .expect("resource owner IDs exhausted");
        Self {
            owner,
            slots: Vec::new(),
            free: Vec::new(),
        }
    }
}

impl<T> Slots<T> {
    pub fn insert(&mut self, value: T) -> SlotKey {
        let index = if let Some(index) = self.free.pop() {
            self.slots[index].value = Some(value);
            index
        } else {
            let index = self.slots.len();
            self.slots.push(Slot {
                generation: 0,
                value: Some(value),
            });
            index
        };
        SlotKey {
            owner: self.owner,
            index,
            generation: self.slots[index].generation,
        }
    }

    fn index(&self, key: SlotKey) -> Option<usize> {
        let slot = self.slots.get(key.index)?;
        (self.owner == key.owner && slot.generation == key.generation).then_some(key.index)
    }

    pub fn get(&self, key: SlotKey) -> Option<&T> {
        self.slots[self.index(key)?].value.as_ref()
    }

    pub fn get_mut(&mut self, key: SlotKey) -> Option<&mut T> {
        let index = self.index(key)?;
        self.slots[index].value.as_mut()
    }

    pub fn remove(&mut self, key: SlotKey) -> Option<T> {
        let index = self.index(key)?;
        let slot = &mut self.slots[index];
        let value = slot.value.take()?;
        if let Some(next) = slot.generation.checked_add(1) {
            slot.generation = next;
            self.free.push(index);
        }
        Some(value)
    }
}
