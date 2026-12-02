use std::ptr;

use crate::{
    buffer::{
        pool,
        pool::{
            owners::{Key, key},
            state,
        },
        storage::regions,
    },
    mem::rc,
};

#[repr(C, align(8))]
pub(in crate::buffer) struct Slot<K: crate::buffer::raw::Backing = super::Plain> {
    pub(super) prefix: regions::Prefix,
    pub(super) link: K::Link,
}

// SAFETY: Slot retains its exact initialized prefix and embedded reference domain.
unsafe impl<K: crate::buffer::raw::Backing> crate::mem::raw::Edge for Slot<K> {
    fn count(&self) -> &crate::mem::raw::Count {
        crate::mem::raw::Edge::count(&self.prefix)
    }
}

// SAFETY: each slot edge retains its exact published pool until terminal release.
unsafe impl<K: crate::buffer::raw::Backing> crate::mem::raw::Target for Slot<K> {
    unsafe fn destroy(pointer: ptr::NonNull<Self>) {
        // SAFETY: Last transfers this slot with its live key and pool still intact.
        let (slots, key) = unsafe { super::Ptr::<K, super::Any>::from_owner(pointer.cast()) };
        Retired { slots, key }.finish();
    }
}

/// One freshly initialized nonempty slot list before its first acquisition.
#[repr(transparent)]
pub(in crate::buffer::pool) struct Seed<K, S> {
    slots: super::Ptr<K, S>,
}

/// Exact terminal slot state produced only by the last live edge.
#[repr(C)]
pub(super) struct Retired<K, S> {
    slots: super::Ptr<K, S>,
    key: Key,
}

impl<K: crate::buffer::raw::Backing, S> Seed<K, S> {
    /// # Safety
    /// The core must have just published a nonempty Slot list initialized in
    /// index order and must not have exposed any acquisition capability.
    pub(super) const unsafe fn from_ptr(core: super::Ptr<K, S>) -> Self {
        Self { slots: core }
    }

    pub(in crate::buffer::pool) fn take(self) -> pool::Span<K, pool::Owned, S> {
        // SAFETY: Seed proves index zero belongs to this exact freshly
        // initialized nonempty list and is its current free-list head.
        let key = unsafe { Key::new(0) };
        // SAFETY: Seed owns this initialized head until the first acquisition.
        unsafe { self.slots.take(key) }
    }

    pub(in crate::buffer::pool) fn into_span(self) -> pool::Span<K, pool::Owned, S> {
        let span = self.take();
        super::Header::detach(span.slots);
        span
    }
}

impl<K: crate::buffer::raw::Backing> Slot<K> {
    /// # Safety
    /// The caller must transfer one live edge for this exact pool slot.
    pub(in crate::buffer::pool) unsafe fn release<S>(slots: super::Ptr<K, S>, key: Key) {
        use crate::mem::raw::Edge;

        // SAFETY: the caller transfers its one live edge to this exact slot.
        if K::COUNTED && unsafe { Edge::release(slots.slot(key)) } != rc::Release::Last {
            return;
        }
        Retired { slots, key }.finish();
    }
}

impl<K: crate::buffer::raw::Backing, S> Retired<K, S> {
    pub(super) fn finish(self) {
        {
            let header = self.slots.header();
            let slot = self.slots.slot(self.key);
            // SAFETY: Retired owns this exact detached slot until publication.
            unsafe { self.key.recycle(&header.free, &slot.prefix) };
            header.available.set(header.available.get() + 1);
        }
        super::Header::retire(self.slots);
    }
}

const _: () = {
    assert!(size_of::<Slot>() == 8);
    assert!(size_of::<Slot<super::Resident<'static>>>() == 16);
    assert!(align_of::<Slot>() == 8);
    assert!(size_of::<Seed<super::Plain, state::Uninit>>() == size_of::<usize>());
    assert!(size_of::<Retired<super::Plain, state::Uninit>>() == 2 * size_of::<usize>());
    assert!(size_of::<(super::Ptr<super::Plain, super::Any>, Key)>() == 2 * size_of::<usize>());
    assert!(
        size_of::<(super::Ptr<super::Resident<'_>, super::Any>, Key)>() == 2 * size_of::<usize>()
    );
};

impl<K: crate::buffer::raw::Backing> Slot<K> {
    pub(super) unsafe fn initialize(base: super::Base<K>, slots: u32, link: K::Link) {
        // SAFETY: Layout places exactly `slots` Slot cells immediately after
        // the Header cell owned by this unpublished allocation base.
        let base = unsafe { base.slots().as_ptr() };
        for index in 0..slots {
            let next = key::link(index + 1, slots);
            // SAFETY: every index is in the allocated Slot array and is
            // initialized exactly once before the pool is published.
            unsafe {
                base.add(index as usize).write(Self {
                    prefix: regions::Prefix::empty(next),
                    link: link.clone(),
                });
            }
        }
    }

    /// # Safety
    /// The slot still contains its live key, before free-list publication.
    pub(super) unsafe fn key(&self) -> Key {
        // SAFETY: the caller retains the exact key published at activation.
        unsafe { Key::new(self.prefix.word()) }
    }
}
