use std::mem;

use crate::depot::{self, queue::indexed::fifo};

/// One plane loan; the resident field cannot be reached through it.
pub struct Plane<
    'a,
    T,
    P,
    const N: usize,
    const Q: usize,
    const LINKED: bool,
    const FRONT: bool = false,
    C: depot::raw::ChainCount = u32,
>(pub(in crate::depot::queue::indexed::fifo) fifo::raw::Entry<'a, T, P, N, C>);

impl<'a, P, const N: usize, const Q: usize, const FRONT: bool> Plane<'a, (), P, N, Q, true, FRONT> {
    pub fn unlink(self) -> Plane<'a, (), P, N, Q, false> {
        self.detach();
        Plane(self.0)
    }
}

impl<T, P, const N: usize, const Q: usize, const LINKED: bool, C: depot::raw::ChainCount>
    Plane<'_, T, P, N, Q, LINKED, false, C>
{
    pub(in crate::depot::queue::indexed::fifo) fn write(
        fifo::raw::Exclusive(Self(entry)): fifo::raw::Exclusive<Self>,
        value: T,
    ) {
        let (chain, lane) = entry.store.selected::<Q>();
        let hook = &entry.hooks()[Q];
        unsafe { entry.value::<Q>().write(mem::MaybeUninit::new(value)) };
        if LINKED {
            unsafe { chain.rotate::<0, _>(&lane, entry.position(), hook, false) };
        } else {
            unsafe { chain.link_back::<0, _>(&lane, entry.position(), hook) };
        }
    }
}

impl<T, P, const N: usize, const Q: usize> Plane<'_, T, P, N, Q, false> {
    pub fn push_back(self, value: T) {
        Self::write(fifo::raw::Exclusive(self), value);
    }
}

impl<T: Copy, P, const N: usize, const Q: usize> Plane<'_, T, P, N, Q, true> {
    pub(in crate::depot::queue::indexed) fn replace_back(self, value: T) {
        Self::write(fifo::raw::Exclusive(self), value);
    }
}

impl<T, P, const N: usize, const Q: usize, const FRONT: bool> Plane<'_, T, P, N, Q, true, FRONT> {
    pub fn get(&self) -> &T {
        // SAFETY: this exclusive plane holds the initialized payload for this borrow.
        unsafe { (*self.0.value::<Q>()).assume_init_ref() }
    }

    pub fn clear(self) {
        self.detach();
        // SAFETY: this plane owns removal and in-place destruction of its payload.
        unsafe { (*self.0.value::<Q>()).assume_init_drop() };
    }
}

impl<'a, T, P, const N: usize, const Q: usize, const FRONT: bool, C: depot::raw::ChainCount>
    Plane<'a, T, P, N, Q, true, FRONT, C>
{
    pub(in crate::depot::queue::indexed::fifo) fn detach(&self) {
        let entry = &self.0;
        let (chain, lane) = entry.store.selected::<Q>();
        unsafe { chain.unlink::<FRONT>(&lane, entry.position(), &entry.hooks()[Q]) };
    }

    pub(in crate::depot::queue::indexed::fifo) fn copy(self) -> T
    where
        T: Copy,
    {
        // SAFETY: the selected plane retains its initialized Copy payload.
        unsafe { (*self.0.value::<Q>()).assume_init_read() }
    }

    pub fn remove(self) -> (Plane<'a, T, P, N, Q, false, false, C>, T) {
        self.detach();
        // SAFETY: consuming the exclusive plane transfers its initialized payload once.
        let value = unsafe { (*self.0.value::<Q>()).assume_init_read() };
        (Plane(self.0), value)
    }
}
