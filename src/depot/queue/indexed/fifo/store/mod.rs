use std::{cell, mem, ops};

mod sealed;
pub use sealed::{
    entries::{Entry, Plane},
    lane::Lane,
};

use crate::{
    alloc::array,
    depot::{
        capacity,
        queue::{indexed, links},
    },
};

use sealed::node::Node;

/// Fixed storage with an independent payload and link for each plane.
#[repr(transparent)]
pub struct Store<T, P = (), const N: usize = 1, C: crate::depot::raw::ChainCount = u32> {
    block: array::raw::Block<Node<T, P, N>, capacity::Count, [links::raw::Chain<C>; N]>,
}

impl<T, P, const N: usize, C: crate::depot::raw::ChainCount> Default for Store<T, P, N, C> {
    fn default() -> Self {
        const { assert!(N > 0) };
        Self {
            block: array::raw::Block::empty(
                crate::alloc::raw::Empty::EMPTY,
                [const { links::raw::Chain::new() }; N],
            ),
        }
    }
}

impl<T, P, const N: usize, C: crate::depot::raw::ChainCount> Store<T, P, N, C> {
    pub(in crate::depot::queue::indexed) fn try_count(
        count: capacity::Count,
    ) -> Result<Self, crate::alloc::Error>
    where
        P: crate::alloc::Blank,
    {
        const { assert!(N > 0) };
        let mut fill = array::raw::Fill::new(array::raw::Block::try_new(
            count,
            [const { links::raw::Chain::new() }; N],
        )?);
        loop {
            fill = match fill.next() {
                ops::ControlFlow::Continue(vacant) => {
                    let index = vacant.index() as u32;
                    vacant.insert(Node {
                        state: P::BLANK,
                        values: [const { cell::Cell::new(mem::MaybeUninit::uninit()) }; N],
                        hooks: [(); N].map(|()| links::Hook::vacant(index, links::Index::END)),
                    })
                }
                ops::ControlFlow::Break(block) => return Ok(Self { block }),
            };
        }
    }

    pub fn capacity(&self) -> usize {
        self.block.extent().get()
    }

    pub fn get(&self, index: usize) -> Option<Entry<'_, T, P, N, C>> {
        let index = links::Index::within(index, self.block.extent().raw())?;
        Some(Entry { store: self, index })
    }

    pub fn iter(&self) -> impl Iterator<Item = Entry<'_, T, P, N, C>> {
        links::Index::positions(0..self.block.extent().raw())
            .map(move |index| Entry { store: self, index })
    }

    pub(in crate::depot::queue::indexed) fn resident_ptr(&mut self, index: links::Index) -> *mut P {
        let row = self.block.as_mut_ptr().wrapping_add(index.get());
        row.wrapping_byte_add(mem::offset_of!(Node<T, P, N>, state))
            .cast()
    }

    pub fn queue<const Q: usize>(&self) -> Lane<'_, T, P, N, C, Q> {
        const { assert!(Q < N) };
        Lane(self)
    }
}

impl<T, P, const N: usize, C: crate::depot::raw::ChainCount> Drop for Store<T, P, N, C> {
    fn drop(&mut self) {
        if !mem::needs_drop::<T>() {
            return;
        }
        Node::drop_values(&mut self.block);
    }
}

impl<T: Copy, P: crate::alloc::Blank, const N: usize> Store<T, P, N, ()> {
    pub fn try_new(capacity: usize) -> Result<Self, crate::alloc::Error> {
        Self::try_count(capacity::Count::try_count(
            capacity,
            crate::alloc::Error::Overflow,
        )?)
    }
}

impl<T: Copy, P, const N: usize> Store<T, P, N, ()> {
    pub fn try_entry(&self, index: usize) -> Result<Entry<'_, T, P, N, ()>, indexed::Bounds> {
        self.get(index).ok_or(indexed::Bounds {
            index,
            capacity: self.capacity(),
        })
    }
}

const _: () = {
    assert!(mem::size_of::<Store<u64, (), 1, ()>>() == 24);
    assert!(mem::size_of::<Store<u64, (), 2, ()>>() == 32);
    assert!(mem::size_of::<Entry<'_, u64, (), 1, ()>>() == 16);
    assert!(mem::size_of::<Option<Entry<'_, u64, (), 1, ()>>>() == 16);
    assert!(mem::size_of::<Entry<'_, u64, (), 2, ()>>() == 16);
    assert!(mem::size_of::<Option<Entry<'_, u64, (), 2, ()>>>() == 16);
};
