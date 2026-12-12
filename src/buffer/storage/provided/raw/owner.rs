use crate::{
    buffer::{
        self,
        storage::{provided, range},
    },
    mem,
};
use std::{cell, marker, mem::ManuallyDrop, ptr};

/// One live external edge branded by its arena allocation.
#[derive(Debug)]
pub struct Owner<'d, A, L: provided::raw::Layout = cell::Cell<u32>> {
    pub(super) entry: ptr::NonNull<provided::raw::Entry<L>>,
    pub(super) scope: marker::PhantomData<(*mut &'d L, A)>,
}

const _: () = {
    assert!(size_of::<Owner<'_, super::Open>>() == size_of::<usize>());
    assert!(size_of::<super::Paid<((), ())>>() == 0);
    assert!(size_of::<Option<Owner<'_, super::Paid<((), ())>, ()>>>() == size_of::<usize>());
    assert!(size_of::<Option<Owner<'_, super::Open, ()>>>() == size_of::<usize>());
};

impl<'d, L: provided::raw::Layout> Owner<'d, super::Open, L> {
    pub fn bill<A: super::Bill>(self) -> Owner<'d, A, L> {
        Owner {
            entry: ManuallyDrop::new(self).entry,
            scope: marker::PhantomData,
        }
    }
}

impl<A, L: provided::raw::Layout> range::End for Owner<'_, A, L> {
    const EMPTY: Option<Self> = None;
}

impl<A, L: provided::raw::Layout> buffer::Residency for Owner<'_, A, L> {
    fn resident(&self) -> usize {
        // SAFETY: the external edge retains the slot and its admitted resident ceiling.
        unsafe { self.entry.as_ref().capacity() as usize }
    }
}

impl<A, L: provided::raw::Layout> Drop for Owner<'_, A, L> {
    fn drop(&mut self) {
        // SAFETY: Drop consumes this owner's sole external edge exactly once.
        let entry = unsafe { self.entry.as_ref() };
        if mem::raw::Edge::is_empty(entry) {
            // SAFETY: the expired external edge was the last edge for its domain.
            unsafe { entry.domain.as_ref() }
                .returned
                .finish(provided::raw::Ready {
                    entry: self.entry,
                    scope: marker::PhantomData,
                });
        } else {
            entry.state.set(provided::raw::Phase::ReturnOnLastAccount);
        }
    }
}

impl<A, L: provided::raw::Layout> buffer::Residency for &Owner<'_, A, L> {
    fn resident(&self) -> usize {
        (**self).resident()
    }
}
