use std::{marker, mem, ops};

use crate::{
    alloc::{self, array},
    base::marker::ThreadBound,
    depot::{
        self,
        arena::slab::{self, key},
        capacity,
        index::Initialized,
        queue::{
            links,
            round::set::{Physical, Ready, Set},
        },
    },
};

type Head<'a, T, Tag, const MAX: u32> =
    depot::raw::Proof<(&'a mut slab::Store<T, Tag, MAX>, links::Index), Initialized<Ready<true>>>;

pub(in crate::depot::queue::round::set) struct Order<Tag> {
    pub(in crate::depot::queue::round::set) storage:
        array::raw::Block<links::Hook, capacity::Count, links::raw::Cycle>,
    confined: marker::PhantomData<(ThreadBound, key::Handle<Tag>)>,
}

impl<Tag> Order<Tag> {
    pub(in crate::depot::queue::round::set) fn physical<T, const MAX: u32>(
        proof: Physical<&Set<T, Tag, MAX>, Tag, MAX>,
    ) -> Physical<&slab::Store<T, Tag, MAX>, Tag, MAX> {
        let (set, key) = proof.into_inner();
        // SAFETY: the set's physical extent is precisely its resident store's extent.
        unsafe { depot::raw::Proof::new((&set.values, key)) }
    }

    pub(in crate::depot::queue::round::set) fn split<T, const MAX: u32>(
        proof: Physical<&mut Set<T, Tag, MAX>, Tag, MAX>,
    ) -> (Physical<&mut slab::Store<T, Tag, MAX>, Tag, MAX>, &Self) {
        let (set, key) = proof.into_inner();
        // SAFETY: the exclusive resident store and immutable schedule are disjoint fields of this exact set.
        (
            unsafe { depot::raw::Proof::new((&mut set.values, key)) },
            &set.order,
        )
    }

    pub(in crate::depot::queue::round::set) fn first<T, const MAX: u32>(
        set: &mut Set<T, Tag, MAX>,
    ) -> Option<(Head<'_, T, Tag, MAX>, &Self)> {
        let index = set.order.storage.state().first()?;
        // SAFETY: this scheduled head is live in the original exclusively borrowed set.
        let resident = unsafe { depot::raw::Proof::new((&mut set.values, index)) };
        Some((resident, &set.order))
    }

    pub(in crate::depot::queue::round::set) fn try_new(
        count: capacity::Count,
    ) -> Result<Self, alloc::Error> {
        let block = array::raw::Block::try_new(count, links::raw::Cycle::new())?;
        let mut fill = array::raw::Fill::new(block);
        let storage = loop {
            fill = match fill.next() {
                ops::ControlFlow::Continue(vacant) => {
                    let hook = links::Hook::vacant(vacant.index() as u32, links::Index::END);
                    vacant.insert(hook)
                }
                ops::ControlFlow::Break(storage) => break storage,
            };
        };
        Ok(Self {
            storage,
            confined: marker::PhantomData,
        })
    }
}

// SAFETY: the joint owner retains every initialized hook for its full lifetime.
unsafe impl<Tag> crate::depot::raw::Hooks for Order<Tag> {
    unsafe fn hook_raw(&self, index: links::Index) -> &links::Hook {
        // SAFETY: the ring/capability retains this exact initialized resident.
        unsafe { self.storage.get_unchecked(index.get()) }
    }
}

const _: () = {
    let _: [(); mem::size_of::<links::Hook>()] = [(); 2 * mem::size_of::<u32>()];
    let _: [(); mem::size_of::<Order<()>>()] = [(); 2 * mem::size_of::<usize>()];
};
