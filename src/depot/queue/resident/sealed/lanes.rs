use std::{cell, convert::Infallible, marker, num, ops::ControlFlow};

use crate::{
    alloc::{self, plane},
    base::marker::ThreadBound,
    depot::{
        Bounds,
        queue::{
            At, links,
            resident::{self, Capacity, Error, Extent, Fixed, Lane, Storage},
        },
    },
};

/// Stable resident values partitioned among FIFO lanes and an active ring.
pub struct Lanes<W, L = num::NonZero<usize>, G = Infallible, P = Infallible> {
    pub(in crate::depot::queue::resident) storage: Storage<resident::raw::Entry<W, G>, L>,
    thread: marker::PhantomData<(ThreadBound, P)>,
    pub(in crate::depot::queue::resident) round: links::raw::Cycle,
    pub(in crate::depot::queue::resident) free: links::Free,
    draining: cell::Cell<bool>,
}

impl<W, L, G, P> Lanes<W, L, G, P> {
    pub fn try_new(capacity: usize, lanes: L) -> Result<Self, Error>
    where
        L: Extent,
    {
        let extent = Capacity::new(capacity, lanes)?;
        let count = extent.count;
        let fill = alloc::raw::Uninit::try_new(extent)
            .map_err(Error::Exhausted)?
            .fill::<plane::Root>();
        let memory = resident::seed::<true, _, _>(fill);
        Ok(Self {
            storage: resident::seed::<false, _, _>(memory.fill::<plane::Tail>()).finish(()),
            thread: marker::PhantomData,
            round: links::raw::Cycle::new(),
            free: links::Free::seeded(count.get()),
            draining: cell::Cell::new(false),
        })
    }

    pub fn has_waiters(&self) -> bool {
        !self.round.is_empty()
    }

    pub fn begin_drain(&self) {
        self.draining.set(true);
    }

    pub fn is_draining(&self) -> bool {
        self.draining.get()
    }

    /// Reports whether draining has work and settles an empty drain.
    pub fn drain_ready(&self) -> ControlFlow<()> {
        if !self.is_draining() {
            return ControlFlow::Break(());
        }
        if self.has_waiters() {
            return ControlFlow::Continue(());
        }
        self.draining.set(false);
        ControlFlow::Break(())
    }

    /// Takes the next value in drain order and ends draining at quiescence.
    #[must_use = "a drained item remains caller-owned"]
    pub fn drain_next(&self) -> Option<W> {
        if !self.draining.get() {
            return None;
        }
        let next = resident::raw::Entry::take_active::<false, _, _>(self);
        if next.is_none() {
            self.draining.set(false);
        }
        next
    }
}

impl<W, L> Lanes<W, L> {
    /// Borrows lane zero, retained by every constructor's nonzero extent.
    pub fn first(&self) -> At<'_, Self, Lane> {
        unsafe { At::new(self, links::Index::ZERO) }
    }

    pub(in crate::depot::queue::resident) fn try_key(
        &self,
        index: usize,
    ) -> Result<links::Index, Bounds<usize, num::NonZero<u32>>> {
        let capacity = self.storage.extent().lanes;
        links::Index::within(index, capacity.get()).ok_or(Bounds { index, capacity })
    }

    pub fn take_next(&self) -> Option<W> {
        if self.is_draining() {
            return None;
        }
        resident::raw::Entry::take_active::<true, _, _>(self)
    }
}

impl<W> Lanes<W> {
    pub fn try_lane(
        &self,
        index: usize,
    ) -> Result<At<'_, Self, Lane>, Bounds<usize, num::NonZero<u32>>> {
        Ok(unsafe { At::new(self, self.try_key(index)?) })
    }
}

impl<W, G, P, const N: usize> Lanes<W, Fixed<N>, G, P> {
    pub fn lane<const I: usize>(&self) -> At<'_, Self, Lane> {
        const { assert!(I < N && N <= u32::MAX as usize) };
        unsafe { At::new(self, links::Index::ordinal(I)) }
    }
}
