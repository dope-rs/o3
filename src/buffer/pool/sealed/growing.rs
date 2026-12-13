use std::{cell::Cell, marker, mem::MaybeUninit, num, ptr};

use crate::{
    alloc,
    alloc::array,
    buffer::pool::{Borrowed, GrowingError, Layout, NonEmpty, Owned, Pool, Span, owners, state},
};

/// A pool that allocates bounded geometric groups on demand.
/// Groups stay at stable addresses, preserving both owned and borrowed slots
/// across later growth.
pub struct Growing {
    groups: array::raw::Block<Cell<MaybeUninit<Pool>>, usize>,
    plan: Layout,
    allocated: Cell<u32>,
    initialized: Cell<u8>,
    hint: Cell<u8>,
}

impl Growing {
    /// Creates the first slot group eagerly and reserves every group pointer.
    pub fn try_new(plan: Layout) -> Result<Self, alloc::Exhausted> {
        Self::try_groups(plan, NonEmpty::new(plan.capacity()))
    }

    /// Allocates exactly `warm` initial slots without reducing the growth bound.
    /// Rejects a warm group larger than the plan before allocating anything.
    pub fn try_warm(plan: Layout, warm: num::NonZero<u32>) -> Result<Self, GrowingError> {
        Self::try_groups(plan, plan.try_prefix(warm)?).map_err(GrowingError::Exhausted)
    }

    fn try_groups(plan: Layout, first: NonEmpty) -> Result<Self, alloc::Exhausted> {
        let first = first.into_layout();
        let warm = first.slots();
        let slots = plan.slots();
        let count = if slots == 0 {
            0
        } else {
            let shift = slots.bit_width() - warm.bit_width();
            (1 + shift + u32::from((warm << shift) < slots)) as u8
        };
        let groups = array::Plan::from(count).try_allocate(())?;
        let growing = Self {
            groups: array::raw::Fill::new(groups).blank(),
            plan,
            allocated: Cell::new(0),
            initialized: Cell::new(0),
            hint: Cell::new(0),
        };
        if let Some(cell) = growing.groups.first() {
            growing.insert(cell, 0, warm, Pool::try_from(first)?);
        }
        Ok(growing)
    }

    /// Returns whether every configured slot is already claimed.
    pub fn is_full(&self) -> bool {
        let groups = self.published();
        groups.len() == self.groups.len() && groups.iter().all(|pool| pool.available() == 0)
    }

    /// Acquires a slot tied to this pool borrow, retaining it through growth.
    pub fn try_borrow(
        &self,
    ) -> Result<Option<Span<owners::Plain, Borrowed<'_>>>, alloc::Exhausted> {
        self.acquire(Borrowed(marker::PhantomData))
    }

    /// Acquires an owned lease, growing only after every published group is full.
    pub fn try_acquire(&self) -> Result<Option<Span>, alloc::Exhausted> {
        self.acquire(Owned)
    }

    fn acquire<M: Copy>(
        &self,
        root: M,
    ) -> Result<Option<Span<owners::Plain, M>>, alloc::Exhausted> {
        loop {
            let groups = self.published();
            let hint = usize::from(self.hint.get());
            if let Some(group) = groups.get(hint)
                && let Some(span) = owners::raw::Ptr::acquire(group, root)
            {
                return Ok(Some(span));
            }
            for (index, group) in groups.iter().enumerate() {
                if index != hint
                    && let Some(span) = owners::raw::Ptr::acquire(group, root)
                {
                    self.hint.set(index as u8);
                    return Ok(Some(span));
                }
            }
            let Some(cell) = self.groups.get(groups.len()) else {
                return Ok(None);
            };
            let before = self.allocated.get();
            let layout = self.plan.next(before);
            let seed = owners::raw::Block::<owners::Plain, state::Uninit>::try_seed(layout)?;
            let (group, span) = seed.take(root);
            if self.allocated.get() != before {
                continue;
            }
            let total = before + layout.into_layout().slots();
            self.insert(cell, groups.len() as u8, total, group);
            return Ok(Some(span));
        }
    }

    fn insert(&self, cell: &Cell<MaybeUninit<Pool>>, index: u8, total: u32, group: Pool) {
        cell.set(MaybeUninit::new(group));
        self.allocated.set(total);
        self.initialized.set(index + 1);
        self.hint.set(index);
    }

    /// The initialized group pointers occupy a permanent prefix of the reserved table.
    fn group_ptrs(&self) -> *mut [Pool] {
        ptr::slice_from_raw_parts_mut(
            self.groups.as_ptr().cast_mut().cast(),
            self.initialized.get() as usize,
        )
    }

    fn published(&self) -> &[Pool] {
        // SAFETY: insert only appends; published groups stay live and never move.
        unsafe { &*self.group_ptrs() }
    }
}

const _: () = {
    assert!(size_of::<Growing>() == 4 * size_of::<usize>());
    assert!(size_of::<Result<Growing, alloc::Exhausted>>() == size_of::<Growing>());
};

impl Drop for Growing {
    fn drop(&mut self) {
        // SAFETY: the exclusive owner destroys its entire initialized prefix exactly once.
        unsafe { ptr::drop_in_place(self.group_ptrs()) };
    }
}
