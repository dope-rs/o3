use std::{mem, ops};

use crate::depot::{
    self, capacity,
    index::Initialized,
    queue::{
        At, links,
        resident::{self, Lane, Lanes},
        round,
    },
};

mod binding;

pub(in crate::depot::queue::resident) use binding::Binding;

/// One resident entry borrowed together with its exact compact identity.
pub struct View<'a, T> {
    item: &'a depot::raw::Node<T>,
    key: links::Index,
}

impl<T> ops::Deref for View<'_, T> {
    type Target = depot::raw::Node<T>;

    fn deref(&self) -> &Self::Target {
        self.item
    }
}

const _: () = {
    assert!(mem::size_of::<View<'static, u64>>() == 2 * mem::size_of::<usize>());
    assert!(mem::size_of::<Option<View<'static, u64>>>() == 2 * mem::size_of::<usize>());
};

impl<'a, T> View<'a, T> {
    pub fn new(
        source: depot::raw::Proof<(&'a [depot::raw::Node<T>], links::Index), Initialized<Self>>,
    ) -> Self {
        let (entries, key) = source.into_inner();
        Self::at(unsafe { At::new(entries, key) })
    }

    fn at(place: At<'a, [depot::raw::Node<T>], capacity::Physical>) -> Self {
        let (_, key) = place.parts();
        let item = links::Index::resolve(place);
        Self { item, key }
    }

    /// # Safety
    /// The free chain belongs to these entries. Publish the returned hook directly
    /// to a list that overwrites both links before either is observed.
    pub unsafe fn reserve_back(
        free: &links::Free,
        entries: &'a [depot::raw::Node<T>],
    ) -> Option<Self> {
        let view = Self::at(unsafe { At::new(entries, free.front()?) });
        unsafe { free.acquire_hook(view.hook()) };
        Some(view)
    }

    pub fn key(&self) -> &links::Index {
        &self.key
    }

    /// Returns the detached proof for a parked hook and clears its marker.
    pub fn try_unpark(&self) -> Option<links::raw::Detached<'a>> {
        let hook = self.item.hook();
        if self.key.is_linked(hook) || !self.is_parked() {
            return None;
        }
        hook.next.set(links::Index::END);
        // SAFETY: the self-links identified this exact hook as parked outside every list.
        Some(unsafe { self.detached() })
    }

    /// An active lease points to itself only while its grant is parked.
    fn is_parked(&self) -> bool {
        self.item.hook().next.get() == self.key.raw()
    }

    /// # Safety
    /// This view owns its exact detached hook outside every list.
    unsafe fn detached(&self) -> links::raw::Detached<'a> {
        unsafe { At::new(self.item.hook(), self.key) }.claim_hook()
    }
}

impl<'a> View<'a, links::raw::Chain> {
    pub fn published<'d, W, P>(
        owner: &'a Lanes<W, depot::raw::Domain<'d, P>>,
        index: depot::raw::Published<'d, P>,
    ) -> At<'a, Lanes<W, depot::raw::Domain<'d, P>>, Lane> {
        unsafe { At::new(owner, links::Index::from(index.position())) }
    }

    pub(in crate::depot::queue::resident) fn join<W, L, G, P>(
        lane: resident::raw::Selected<'a, W, L, G, P>,
    ) -> resident::raw::Joined<'a, W, G> {
        let (owner, index) = lane.parts();
        round::Join::from_lane(
            owner.storage.as_ref(),
            unsafe { At::new(owner.storage.tail(), index) },
            &owner.round,
        )
    }
}
