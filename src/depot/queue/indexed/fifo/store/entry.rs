use std::{cell, mem, ptr};

use crate::depot::{
    map,
    queue::{
        indexed::fifo::store::{Lane, Node, Plane, Selected, Store},
        links,
    },
};

/// A persistent physical slot in its original fixed allocation.
pub struct Entry<'a, T, P = (), const N: usize = 1, C: crate::depot::raw::ChainCount = u32> {
    pub(super) store: &'a Store<T, P, N, C>,
    pub(super) node: ptr::NonNull<Node<T, P, N>>,
}

impl<'a, T, P, const N: usize, C: crate::depot::raw::ChainCount> Entry<'a, T, P, N, C> {
    pub fn state(&self) -> &'a P {
        // SAFETY: the original row retains an initialized resident for this shared loan.
        unsafe { &*ptr::addr_of!((*self.node.as_ptr()).state) }
    }

    pub(in crate::depot::queue::indexed) fn position(&self) -> links::Index {
        // SAFETY: both pointers belong to this fixed allocation and each node has a hook.
        let index = unsafe { self.node.as_ptr().offset_from(self.store.block.as_ptr()) };
        unsafe { links::Index::new_usize(index as usize) }
    }

    pub(in crate::depot::queue::indexed) fn is_linked<const Q: usize>(
        &self,
        index: links::Index,
    ) -> bool {
        const { assert!(Q < N) };
        index.is_linked(unsafe { self.hook(Q) })
    }

    pub(in crate::depot::queue::indexed) fn value<const Q: usize>(
        &self,
    ) -> *mut mem::MaybeUninit<T> {
        const { assert!(Q < N) };
        // SAFETY: project only the admitted Cell, without borrowing the resident field.
        let cells = unsafe { ptr::addr_of!((*self.node.as_ptr()).values) };
        unsafe { (&*cells.cast::<cell::Cell<mem::MaybeUninit<T>>>().add(Q)).as_ptr() }
    }
}

impl<T, P, const N: usize, C: crate::depot::raw::ChainCount> Entry<'_, T, P, N, C> {
    /// # Safety
    /// This slot is the current head of plane Q at index.
    pub(in crate::depot::queue) unsafe fn take_head<const Q: usize>(
        &self,
        index: links::Index,
    ) -> T {
        unsafe { self.unlink::<Q, true>(index) };
        unsafe { (*self.value::<Q>()).assume_init_read() }
    }

    /// # Safety
    /// The slot at index is linked in plane Q; FRONT retains its current head.
    pub(in crate::depot::queue::indexed) unsafe fn unlink<const Q: usize, const FRONT: bool>(
        &self,
        index: links::Index,
    ) {
        let hooks = Lane::<_, _, N, C, Q>(self.store);
        unsafe {
            hooks
                .chain()
                .detach_hook::<FRONT, 0, _>(&hooks, index, self.hook(Q))
        }
        .0
        .idle();
    }

    /// # Safety
    /// The slot at index is vacant, or its previous payload is Copy and may be replaced.
    /// LINKED is its current membership in plane Q; no user code may intervene.
    pub(in crate::depot::queue::indexed) unsafe fn write_back<
        const Q: usize,
        const LINKED: bool,
    >(
        &self,
        index: links::Index,
        value: T,
    ) {
        let hooks = Lane::<_, _, N, C, Q>(self.store);
        let chain = hooks.chain();
        let vacant = if LINKED {
            unsafe { chain.detach_hook::<false, 0, _>(&hooks, index, self.hook(Q)) }.0
        } else {
            unsafe { links::Detached::new(self.hook(Q), index) }
        };
        unsafe { self.value::<Q>().write(mem::MaybeUninit::new(value)) };
        unsafe { chain.push(&hooks, vacant) };
    }
}

impl<T: Copy, P, const N: usize> Entry<'_, T, P, N, ()> {
    pub fn index(&self) -> usize {
        self.position().get()
    }

    /// Returns a snapshot while its plane remains linked.
    pub fn get<const Q: usize>(&self) -> Option<T> {
        self.is_linked::<Q>(self.position())
            .then(|| unsafe { (*self.value::<Q>()).assume_init_read() })
    }

    pub fn push<const Q: usize>(&self, value: T) {
        let index = self.position();
        // SAFETY: membership cannot change between observation and publication; T is Copy.
        if self.is_linked::<Q>(index) {
            unsafe { self.write_back::<Q, true>(index, value) };
        } else {
            unsafe { self.write_back::<Q, false>(index, value) };
        }
    }

    pub fn clear<const Q: usize>(&self) {
        let index = self.position();
        if self.is_linked::<Q>(index) {
            // SAFETY: no caller code runs before this same plane releases its copied value.
            unsafe { self.unlink::<Q, false>(index) };
        }
    }
}

impl<'a, T, P, const N: usize, C: crate::depot::raw::ChainCount> Entry<'a, T, P, N, C> {
    /// # Safety
    /// The selected plane is below N.
    pub(in crate::depot::queue::indexed) unsafe fn hook(&self, plane: usize) -> &'a links::Hook {
        // SAFETY: the plane and row are admitted; this borrow projects only the hook.
        unsafe {
            &*ptr::addr_of!((*self.node.as_ptr()).hooks)
                .cast::<links::Hook>()
                .add(plane)
        }
    }
}

impl<'a, P, const N: usize> Entry<'a, (), P, N> {
    /// # Safety
    /// Index belongs to this same physical row under the retained exclusive root loan.
    pub(in crate::depot::queue::indexed) unsafe fn classify<const Q: usize>(
        &self,
        index: links::Index,
    ) -> map::Entry<Plane<'a, P, N, Q, true>, Plane<'a, P, N, Q, false>> {
        const { assert!(Q < N) };
        if self.is_linked::<Q>(index) {
            map::Entry::Occupied(Plane {
                store: self.store,
                index,
            })
        } else {
            map::Entry::Vacant(Plane {
                store: self.store,
                index,
            })
        }
    }

    /// # Safety
    /// Index is this row; plane zero is live, and Q < N retains this exact front.
    pub(in crate::depot::queue::indexed) unsafe fn release<const Q: usize>(
        &self,
        index: links::Index,
    ) {
        for (plane, chain) in self.store.block.state().iter().enumerate() {
            let hook = unsafe { self.hook(plane) };
            if plane == Q {
                let hooks = Selected {
                    store: self.store,
                    plane,
                };
                unsafe { chain.detach_hook::<true, 0, _>(&hooks, index, hook) }
                    .0
                    .idle();
            } else if plane == 0 || index.is_linked(hook) {
                let hooks = Selected {
                    store: self.store,
                    plane,
                };
                unsafe { chain.detach_hook::<false, 0, _>(&hooks, index, hook) }
                    .0
                    .idle();
            }
        }
    }
}
