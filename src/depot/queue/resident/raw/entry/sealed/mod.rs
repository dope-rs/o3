use std::{cell, convert::Infallible, mem};

use crate::depot::queue::{
    At, Linked, links,
    resident::{self, Lanes, handoff},
    round,
};

mod shape;

union Payload<W, G> {
    value: mem::ManuallyDrop<W>,
    grant: mem::ManuallyDrop<G>,
}

/// Storage for the value or grant selected by the resident node's existing links.
pub struct Entry<W, G = Infallible> {
    payload: cell::Cell<mem::MaybeUninit<Payload<W, G>>>,
}

impl<W, G> Default for Entry<W, G> {
    fn default() -> Self {
        Self {
            payload: cell::Cell::new(mem::MaybeUninit::uninit()),
        }
    }
}

impl<W, G> Entry<W, G> {
    fn payload(&self) -> *mut Payload<W, G> {
        self.payload.as_ptr().cast()
    }

    pub fn initialize(&self, value: W)
    where
        W: Copy,
    {
        // SAFETY: the cell permits writing this field without reading its previous contents.
        unsafe { (&raw mut (*self.payload()).value).write(mem::ManuallyDrop::new(value)) };
    }

    /// # Safety
    /// The caller owns this initialized value and consumes it only once.
    pub unsafe fn take(&self) -> W {
        unsafe { mem::ManuallyDrop::take(&mut (*self.payload()).value) }
    }

    /// # Safety
    /// The caller removed the parked grant and owns its single transfer.
    pub(in crate::depot::queue::resident::raw) unsafe fn take_grant(&self) -> G {
        unsafe { mem::ManuallyDrop::take(&mut (*self.payload()).grant) }
    }

    /// # Safety
    /// The index is the front of this lane. ACTIVE also proves the active ring front.
    unsafe fn detach<const ACTIVE: bool, const ROTATE: bool, const PARK: bool>(
        lane: resident::raw::Joined<'_, W, G>,
        index: links::Index,
    ) -> &Self {
        let node = links::Index::resolve(unsafe { At::new(lane.hooks, index) });
        let vacant = Linked::<_, true, ACTIVE>(lane, index, node.hook()).detach::<ROTATE>();
        if PARK {
            vacant.park();
        } else {
            vacant.idle();
        }
        node
    }

    pub(in crate::depot::queue::resident) fn take_active<const ROTATE: bool, L, P>(
        owner: &Lanes<W, L, G, P>,
    ) -> Option<W> {
        let (joined, index) = unsafe {
            round::Join::active(owner.storage.as_ref(), owner.storage.tail(), &owner.round)?
        };
        // SAFETY: an active lane is nonempty and remains the ring front through removal.
        Some(unsafe { Self::detach::<true, ROTATE, false>(joined, index).take() })
    }

    fn pop<const PARK: bool, L, P>(lane: resident::raw::Selected<'_, W, L, G, P>) -> Option<&Self> {
        let lane = resident::raw::View::join(lane);
        let index = lane.entries.first()?;
        // SAFETY: this exact lane supplied its initialized front.
        Some(unsafe { Self::detach::<false, false, PARK>(lane, index) })
    }

    pub(in crate::depot::queue::resident) fn take_front<L, P>(
        lane: resident::raw::Selected<'_, W, L, G, P>,
    ) -> Option<W> {
        // SAFETY: removal hands off this wake once.
        Some(unsafe { Self::pop::<false, _, _>(lane)?.take() })
    }

    pub(in crate::depot::queue::resident) fn offer<L>(
        lane: resident::raw::Selected<'_, W, L, G, usize>,
        grant: G,
    ) -> handoff::Offer<W, G> {
        let Some(entry) = Self::pop::<true, _, _>(lane) else {
            return handoff::Offer::Empty(grant);
        };
        // SAFETY: install the grant into the parked slot before its lease can observe it.
        let value = unsafe { entry.take() };
        unsafe { (&raw mut (*entry.payload()).grant).write(mem::ManuallyDrop::new(grant)) };
        handoff::Offer::Value(value)
    }
}
