use std::{marker, mem};

use crate::{
    alloc,
    depot::{
        self,
        arena::linked::{self, fifo, fifo::ends, head},
        capacity,
    },
    mem::credit,
};

/// Fixed node arena for compact external list and FIFO owners.
pub struct Arena<T, Tag = (), const TRACK: bool = true> {
    pub(in crate::depot) inner: linked::raw::Store<T>,
    domain: marker::PhantomData<fn(Tag) -> Tag>,
}

impl<T, Tag, const TRACK: bool> Arena<T, Tag, TRACK> {
    pub fn try_new(capacity: usize) -> Result<Self, alloc::Error> {
        let capacity = linked::raw::Capacity::new(capacity)?;
        let bundle = capacity.bundle();
        let nodes = bundle.try_allocate()?.root();
        Ok(Self {
            inner: unsafe { linked::raw::Store::bind(capacity, nodes) },
            domain: marker::PhantomData,
        })
    }

    pub fn fifo_iter<'a>(
        proof: depot::raw::Proof<
            (&'a Self, &'a ends::Exclusive<linked::raw::Index<Tag>>),
            linked::Same,
        >,
    ) -> linked::Iter<'a, T, Tag> {
        let (arena, ends) = proof.into_inner();
        unsafe { linked::Iter::new(&arena.inner, ends.head_raw()) }
    }

    pub fn fifo_front<'a, 's>(
        proof: depot::raw::Proof<
            (&'s Self, &'a mut ends::Exclusive<linked::raw::Index<Tag>>),
            linked::Same,
        >,
    ) -> Option<
        depot::raw::Front<
            'a,
            's,
            T,
            TRACK,
            ends::Exclusive<linked::raw::Index<Tag>>,
            linked::raw::Index<Tag>,
        >,
    > {
        let (arena, ends) = proof.into_inner();
        let index = ends.head()?;
        Some(unsafe { depot::raw::Front::new(&arena.inner, ends, index) })
    }

    /// # Safety
    /// One unused node in this exact arena remains reserved through this call.
    /// When TRACK is false, its external credit outlives insertion or cancellation.
    pub unsafe fn reserve(&self) -> linked::raw::Vacant<T, linked::raw::Borrow<'_, T, TRACK>, Tag> {
        unsafe { linked::raw::Vacant::reserve(linked::raw::Borrow(&self.inner)) }
    }
}

impl<T, Tag> Arena<T, Tag> {
    pub fn available(&self) -> usize {
        self.inner.available()
    }

    pub fn try_reserve(
        &self,
        count: capacity::Count,
    ) -> Result<linked::raw::Reserve<T, &linked::raw::Store<T>, Tag>, credit::Error> {
        linked::raw::Reserve::try_new(&self.inner, count)
    }

    pub fn vacant(&self) -> Option<linked::raw::Vacant<T, &'_ linked::raw::Store<T>, Tag>> {
        linked::raw::Vacant::try_new(&self.inner)
    }

    pub fn iter<'a>(
        proof: depot::raw::Proof<(&'a Self, &'a head::List<Tag>), linked::Same>,
    ) -> linked::Iter<'a, T, Tag> {
        let (arena, state) = proof.into_inner();
        unsafe { linked::Iter::new(&arena.inner, state.first()) }
    }

    pub fn cursor<'a>(
        proof: depot::raw::Proof<(&'a Self, &'a mut head::List<Tag>), linked::Same>,
    ) -> linked::raw::Cursor<'a, T, Tag> {
        let (arena, state) = proof.into_inner();
        unsafe { linked::raw::Cursor::new(&arena.inner, state) }
    }

    pub fn front_entry<'a, 's>(
        proof: depot::raw::Proof<(&'s Self, &'a mut head::List<Tag>), linked::Same>,
    ) -> Option<depot::raw::Front<'a, 's, T, true, head::List<Tag>, ()>> {
        let (arena, state) = proof.into_inner();
        state.first().get()?;
        Some(unsafe { depot::raw::Front::new(&arena.inner, state, ()) })
    }

    pub fn pop_front(
        proof: depot::raw::Proof<(&Self, &mut head::List<Tag>), linked::Same>,
    ) -> Option<T> {
        Some(Self::front_entry(proof)?.pop())
    }

    pub fn queue<'a>(
        proof: depot::raw::Proof<(&'a Self, &'a mut fifo::Fifo<Tag>), linked::Same>,
    ) -> linked::raw::Bound<'a, T, Tag> {
        let (arena, state) = proof.into_inner();
        unsafe { linked::raw::Bound::new(state, &arena.inner) }
    }
}

impl<T, Tag, const TRACK: bool> Drop for Arena<T, Tag, TRACK> {
    fn drop(&mut self) {
        unsafe { self.inner.drop_values() };
        let bundle = self.inner.capacity().bundle();
        unsafe { bundle.deallocate(self.inner.pointer().cast()) };
    }
}

const _: [(); mem::size_of::<Arena<u64>>()] = [(); 3 * mem::size_of::<usize>()];
