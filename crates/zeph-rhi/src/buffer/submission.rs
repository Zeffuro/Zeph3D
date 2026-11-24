use std::{
    collections::VecDeque,
    sync::atomic::{AtomicU64, Ordering},
};

use anyhow::{Result, ensure};

use super::{BufferCopyRegion, BufferHandle, BufferSlots};

/// Completion ticket belonging to a single buffer device.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct BufferSubmission {
    owner: u64,
    serial: u64,
}

struct Pending<N> {
    native: N,
    copies: Vec<BufferCopyRegion>,
}

/// Ordered transfer bookkeeping shared by buffer device implementations.
pub struct BufferSubmissions<N> {
    owner: u64,
    issued: u64,
    retired: u64,
    pending: VecDeque<Pending<N>>,
}

impl<N> Default for BufferSubmissions<N> {
    fn default() -> Self {
        static NEXT_OWNER: AtomicU64 = AtomicU64::new(0);
        let owner = NEXT_OWNER
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
            .expect("submission owner IDs exhausted");
        Self {
            owner,
            issued: 0,
            retired: 0,
            pending: VecDeque::new(),
        }
    }
}

impl<N> BufferSubmissions<N> {
    pub fn reserve(&mut self) -> Result<()> {
        ensure!(self.pending.len() < 8, "buffer submission queue is full");
        ensure!(self.issued < u64::MAX, "buffer submission IDs exhausted");
        self.pending.try_reserve(1)?;
        Ok(())
    }

    /// Call after reserving a slot and successfully submitting the validated copies.
    pub fn push(&mut self, native: N, copies: Vec<BufferCopyRegion>) -> BufferSubmission {
        self.issued += 1;
        self.pending.push_back(Pending { native, copies });
        BufferSubmission {
            owner: self.owner,
            serial: self.issued,
        }
    }

    pub fn last_pending(&self) -> Option<BufferSubmission> {
        (self.issued > self.retired).then_some(BufferSubmission {
            owner: self.owner,
            serial: self.issued,
        })
    }

    fn offset(&self, submission: BufferSubmission) -> Result<Option<usize>> {
        ensure!(
            submission.owner == self.owner && submission.serial <= self.issued,
            "invalid buffer submission"
        );
        Ok((submission.serial > self.retired)
            .then(|| (submission.serial - self.retired - 1) as usize))
    }

    pub fn native(&self, submission: BufferSubmission) -> Result<Option<&N>> {
        Ok(self
            .offset(submission)?
            .map(|index| &self.pending[index].native))
    }

    pub fn native_mut(&mut self, submission: BufferSubmission) -> Result<Option<&mut N>> {
        Ok(self
            .offset(submission)?
            .map(|index| &mut self.pending[index].native))
    }

    /// Publishes completed writes in queue order after the backend confirms retirement.
    pub fn retire_through<T>(
        &mut self,
        submission: BufferSubmission,
        slots: &mut BufferSlots<T>,
        mut release: impl FnMut(N),
    ) {
        let Some(index) = self
            .offset(submission)
            .expect("validated buffer submission")
        else {
            return;
        };
        for pending in self.pending.drain(..=index) {
            slots.mark_batch_copied(super::BufferCopyBatch::Regions(&pending.copies));
            release(pending.native);
        }
        self.retired = submission.serial;
    }

    pub fn pending_copies(&self) -> impl Iterator<Item = BufferCopyRegion> + '_ {
        self.pending
            .iter()
            .flat_map(|pending| pending.copies.iter().copied())
    }

    pub fn check_idle(&self, buffer: BufferHandle) -> Result<()> {
        ensure!(
            !self
                .pending_copies()
                .any(|copy| buffer == copy.source || buffer == copy.destination),
            "buffer is in use by an unretired submission"
        );
        Ok(())
    }
}
