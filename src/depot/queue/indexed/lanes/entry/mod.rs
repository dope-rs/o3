use std::{cell, ptr};

pub use error::Error;

use crate::depot::{
    array::Index,
    map::direct,
    queue::{indexed::lanes, links},
};

mod error;

/// One native direct-table slot and the queue topology governed by the same borrow.
pub struct Slot<'a, B, const N: usize> {
    slot: B,
    queues: &'a [links::Chain; N],
}

/// A removed value's exact slot and original FIFO position.
#[must_use = "an unrestored withdrawal leaves its value removed"]
pub(super) struct Withdrawn<
    'a,
    K: crate::depot::raw::Key,
    V,
    const N: usize,
    S: lanes::raw::State<V>,
> {
    slot: direct::Vacant<'a, K, lanes::Node<V, N, S>>,
    queues: &'a [links::Chain; N],
    lane: Option<Index<N>>,
    hook: links::Hook,
}

impl<'a, B, const N: usize> Slot<'a, B, N> {
    pub(in crate::depot) fn new(slot: B, queues: &'a [links::Chain; N]) -> Self {
        Self { slot, queues }
    }
}

impl<'a, K: crate::depot::raw::Key, V, const N: usize, S: lanes::raw::State<V>>
    Occupied<'a, K, V, N, S>
{
    pub fn get(&self) -> &V {
        &self.slot.get().value
    }

    pub fn get_mut(&mut self) -> &mut V {
        &mut self.slot.get_mut().value
    }

    pub fn into_mut(self) -> &'a mut V {
        &mut self.slot.into_mut().value
    }

    pub(in crate::depot) fn state(&self) -> S {
        self.slot.get().state
    }

    pub fn move_to_back(self, target: Index<N>) {
        let index = unsafe { links::Index::new_usize(self.slot.index()) };
        let hooks = self.slot.table();
        // SAFETY: the retained occupied key proves this exact initialized node.
        let node = unsafe { hooks.value(index) };
        let queue = target.get(self.queues);
        // SAFETY: the slot owns this hook and its exact lane, or its vacancy.
        let vacant = match node.lane.get() {
            Some(source) if source == target => {
                return unsafe { queue.rotate(hooks, index, false) };
            }
            Some(source) => {
                let chain = source.get(self.queues);
                unsafe { chain.detach_hook::<false, _>(hooks, index, &node.hook) }.0
            }
            None => unsafe { links::Detached::new(&node.hook, index) },
        };
        unsafe { queue.push(hooks, vacant) };
        node.lane.set(Some(target));
    }

    pub fn unlink(self) {
        self.detach::<true>();
    }

    /// Removes the value while retaining its exact key and original position.
    pub(super) fn take_owned(self) -> (Withdrawn<'a, K, V, N, S>, lanes::raw::Owned<V, S>) {
        let index = self.detach::<false>();
        // SAFETY: unlink retained the exact entry and the pre-resolved index.
        let (slot, node) = unsafe { self.slot.take_at(index) };
        let (lane, hook, value) = node.unpack();
        (
            Withdrawn {
                slot,
                queues: self.queues,
                lane,
                hook,
            },
            value,
        )
    }

    pub fn discard(self) {
        let index = self.detach::<false>();
        // SAFETY: unlink retained the exact occupied entry and resolved index.
        unsafe { self.slot.discard_at(index) };
    }

    pub fn key(&self) -> K {
        self.slot.key()
    }

    pub fn lane(&self) -> Option<Index<N>> {
        self.slot.get().lane.get()
    }

    fn detach<const IDLE: bool>(&self) -> links::Index {
        // SAFETY: this occupied key was admitted within its exact u32-sized table.
        let index = unsafe { links::Index::new_usize(self.slot.index()) };
        let node = unsafe { self.slot.table().value(index) };
        if let Some(lane) = node.lane.get() {
            // SAFETY: this occupied entry retains its exact reciprocal lane.
            let detached = unsafe { lane.get(self.queues).unlink(self.slot.table(), index) };
            if IDLE {
                detached.idle();
                node.lane.set(None);
            }
        }
        index
    }
}

impl<'a, K: crate::depot::raw::Key, V, const N: usize> Occupied<'a, K, V, N> {
    /// Retires queue and table ownership without reading or dropping the value.
    pub fn into_uninit(self) -> Vacancy<'a, K, V, N> {
        self.detach::<false>();
        Slot::new(self.slot.into_uninit(), self.queues)
    }

    /// Retires metadata and transfers destruction of the same resident value.
    pub fn into_owner(self) -> crate::mem::slot::Occupied<'a, V> {
        let mut vacant = self.into_uninit();
        let value = vacant.as_mut_ptr();
        std::mem::forget(vacant);
        unsafe {
            crate::mem::slot::Vacant::new(&mut *value.as_ptr().cast::<std::mem::MaybeUninit<V>>())
                .assume_init()
        }
    }

    pub fn remove(self) -> V {
        let (_, value) = self.take_owned();
        value.into_parts().0
    }
}

impl<'a, K: crate::depot::raw::Key, V, const N: usize, S: lanes::raw::State<V>>
    Withdrawn<'a, K, V, N, S>
{
    /// Restores the exact original lane and FIFO position without another lookup.
    pub(super) fn restore_with(self, value: lanes::raw::Owned<V, S>) -> Occupied<'a, K, V, N, S> {
        // SAFETY: the retained vacancy belongs to this exact u32-sized table.
        let index = unsafe { links::Index::new_usize(self.slot.key().index()) };
        let slot = self
            .slot
            .insert(lanes::Node::from_parts(self.lane, self.hook, value));
        if let Some(lane) = self.lane {
            // SAFETY: this vacancy retained the exclusive table borrow and the
            // original hook, so its two neighbors still bound the same gap.
            unsafe {
                lane.get(self.queues).restore(slot.table(), index);
            }
        }
        Slot::new(slot, self.queues)
    }

    /// Inserts the successor unlinked, ready for its selected destination.
    pub(super) fn insert_with(self, value: lanes::raw::Owned<V, S>) -> Occupied<'a, K, V, N, S> {
        Slot::new(self.slot, self.queues).insert_with(value)
    }
}

impl<'a, K: crate::depot::raw::Key, V, const N: usize, S: lanes::raw::State<V>>
    Vacancy<'a, K, V, N, S>
{
    pub(in crate::depot) fn insert_with(
        self,
        value: lanes::raw::Owned<V, S>,
    ) -> Occupied<'a, K, V, N, S> {
        // SAFETY: the retained vacancy lies inside its original u32-sized table.
        let index = unsafe { links::Index::new_usize(self.slot.key().index()) };
        let slot = self.slot.insert(lanes::Node::new(index, value));
        Slot::new(slot, self.queues)
    }
}

impl<'a, K: crate::depot::raw::Key, V, const N: usize> Vacancy<'a, K, V, N> {
    pub fn as_mut_ptr(&mut self) -> ptr::NonNull<V> {
        let node = self.slot.as_mut_ptr().as_ptr();
        // SAFETY: this vacancy owns the whole node; no reference is created.
        unsafe { ptr::NonNull::new_unchecked(ptr::addr_of_mut!((*node).value).cast()) }
    }

    /// # Safety
    /// This vacancy's exact value is initialized and has no other owner or loan.
    pub unsafe fn assume_init(mut self) -> Occupied<'a, K, V, N> {
        // SAFETY: the retained key names this allocation's exact admitted node.
        let index = unsafe { links::Index::new_usize(self.slot.key().index()) };
        let node = self.slot.as_mut_ptr().as_ptr();
        unsafe {
            ptr::addr_of_mut!((*node).lane).write(cell::Cell::new(None));
            ptr::addr_of_mut!((*node).hook).write(links::Hook::new(index));
            ptr::addr_of_mut!((*node).state).write(());
            Slot::new(self.slot.assume_init(), self.queues)
        }
    }

    pub fn insert(mut self, value: V) -> Occupied<'a, K, V, N> {
        // SAFETY: the vacancy retains this uninitialized node's only publication right.
        unsafe { self.as_mut_ptr().as_ptr().write(value) };
        unsafe { self.assume_init() }
    }
}

pub type Occupied<'a, K, V, const N: usize, S = ()> =
    Slot<'a, direct::Occupied<'a, K, lanes::Node<V, N, S>>, N>;

/// A table vacancy retains the value reservation and all lane metadata.
pub type Vacancy<'a, K, V, const N: usize, S = ()> =
    Slot<'a, direct::Vacant<'a, K, lanes::Node<V, N, S>>, N>;
