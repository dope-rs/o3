use std::mem;

use crate::depot::{
    self,
    queue::{
        indexed::{
            Live, Membership,
            fifo::{self, Plane},
        },
        links,
    },
};

mod drop;

/// A persistent physical slot in its original fixed allocation.
pub struct Entry<'a, T, P = (), const N: usize = 1, C: depot::raw::ChainCount = u32> {
    pub(in crate::depot::queue::indexed::fifo) store: &'a fifo::raw::Store<T, P, N, C>,
    pub(in crate::depot::queue::indexed::fifo) index: links::Index,
}

// SAFETY: the initialized-node proof retains this exact allocation and its original borrow.
unsafe impl<'a, T: Copy, P, const N: usize> depot::raw::Project<usize>
    for &'a fifo::raw::Store<T, P, N, ()>
{
    type Output = Entry<'a, T, P, N, ()>;

    fn project(live: Live<Self, usize>) -> Self::Output {
        let (store, index) = live.into_inner();
        Entry {
            store,
            // SAFETY: this initialized row is below its owner’s u32 capacity and excludes the sentinel.
            index: unsafe { links::Index::new_usize(index) },
        }
    }
}

impl<'a, T, P, const N: usize> Entry<'a, T, P, N> {
    /// # Safety
    pub unsafe fn classify<const Q: usize>(self) -> Membership<'a, T, P, N, Q> {
        fifo::raw::Exclusive(self).classify()
    }
}

impl<'a, T, P, const N: usize, C: depot::raw::ChainCount> Entry<'a, T, P, N, C> {
    /// # Safety
    pub unsafe fn at(store: &'a fifo::raw::Store<T, P, N, C>, index: links::Index) -> Self {
        Self { store, index }
    }

    fn row(&self) -> *const fifo::raw::Node<T, P, N> {
        self.store.block.as_ptr().wrapping_add(self.index.get())
    }

    pub fn state(&self) -> &'a P {
        // SAFETY: this persistent slot retains its resident for the shared store loan.
        unsafe { &(*self.row()).state }
    }

    pub fn position(&self) -> links::Index {
        self.index
    }

    pub(in crate::depot::queue::indexed::fifo) fn hooks(&self) -> &'a [links::Hook; N] {
        // SAFETY: borrow only the initialized hooks, disjoint from outstanding resident loans.
        unsafe { &(*self.row()).hooks }
    }

    pub fn is_linked<const Q: usize>(&self) -> bool {
        const { assert!(Q < N) };
        self.position().is_linked(&self.hooks()[Q])
    }

    pub(in crate::depot::queue::indexed::fifo) fn value<const Q: usize>(
        &self,
    ) -> *mut mem::MaybeUninit<T> {
        const { assert!(Q < N) };
        // SAFETY: the selected cell is initialized independently of its payload and resident.
        (unsafe { &(*self.row()).values })[Q].as_ptr()
    }

    pub(in crate::depot::queue::indexed::fifo) fn row_ref(&self) -> Self {
        Self {
            store: self.store,
            index: self.index,
        }
    }

    /// # Safety
    pub unsafe fn write_back<const Q: usize, const LINKED: bool>(&self, value: T) {
        Plane::<_, _, N, Q, LINKED, false, C>::write(
            fifo::raw::Exclusive(Plane(self.row_ref())),
            value,
        );
    }
}

impl<T: Copy, P, const N: usize> Entry<'_, T, P, N, ()> {
    pub fn index(&self) -> usize {
        self.index.get()
    }

    /// Returns a snapshot while its plane remains linked.
    pub fn get<const Q: usize>(&self) -> Option<T> {
        self.is_linked::<Q>()
            .then(|| Plane::<_, _, N, Q, true, false, ()>(self.row_ref()).copy())
    }

    pub fn push<const Q: usize>(&self, value: T) {
        // SAFETY: membership cannot change before publication and T is Copy.
        if self.is_linked::<Q>() {
            Plane::<_, _, N, Q, true, false, ()>::write(
                fifo::raw::Exclusive(Plane(self.row_ref())),
                value,
            );
        } else {
            Plane::<_, _, N, Q, false, false, ()>::write(
                fifo::raw::Exclusive(Plane(self.row_ref())),
                value,
            );
        }
    }

    pub fn clear<const Q: usize>(&self) {
        if self.is_linked::<Q>() {
            // SAFETY: no caller runs before removal of this same copied payload.
            Plane::<_, _, N, Q, true, false, ()>(self.row_ref()).detach();
        }
    }
}

impl<P, const N: usize> Entry<'_, (), P, N, ()> {
    pub fn push_if_idle<const Q: usize>(&self) {
        if !self.is_linked::<Q>() {
            Plane::<_, _, N, Q, false, false, ()>::write(
                fifo::raw::Exclusive(Plane(self.row_ref())),
                (),
            );
        }
    }
}

impl<P, const N: usize> Entry<'_, (), P, N> {
    /// # Safety
    pub unsafe fn release(&self) {
        for (plane, (chain, hook)) in self
            .store
            .block
            .state()
            .iter()
            .zip(self.hooks())
            .enumerate()
        {
            if plane == 0 || self.position().is_linked(hook) {
                let lane = fifo::raw::Selected(self.store, plane);
                unsafe { chain.unlink::<false>(&lane, self.position(), hook) };
            }
        }
    }
}

// SAFETY: Each instance carries either a compile-time admitted plane or an index from the block’s own planes.
unsafe impl<T, P, const N: usize, C: depot::raw::ChainCount> depot::raw::Hooks
    for fifo::raw::Selected<'_, T, P, N, C>
{
    unsafe fn hook_raw(&self, index: links::Index) -> &links::Hook {
        let Self(store, plane) = self;
        unsafe { Entry::at(store, index).hooks().get_unchecked(*plane) }
    }
}
