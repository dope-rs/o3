//! Generation-keyed owned payloads with intrusive FIFO scheduling.

pub use error::Error;
pub use sealed::{
    drain::Drain,
    paired::{Conflict, Node, PairError, Paired, Pending, Table, Ticket, Vacancy},
    slot::Slot,
    vacant::Vacant,
};

mod error;
pub mod phase;
mod sealed;

use std::mem;

use crate::depot::{
    self,
    arena::slab::key,
    array::Index,
    capacity,
    queue::{group::capacity::Count, indexed::slab, links, tagged},
};

pub struct Slab<
    T,
    Tag = (),
    const MAX: u32 = { u32::MAX },
    H: depot::raw::IndexedHook = links::Hook,
    const N: usize = 0,
    C: depot::raw::Count = capacity::Count,
> {
    pub(in crate::depot) block: depot::raw::IndexedBlock<T, Tag, MAX, H, N, C>,
    chain: H::Chain,
}

impl<T, Tag, const MAX: u32, const N: usize> Slab<T, Tag, MAX, tagged::raw::Hook, N> {
    pub fn try_group(capacity: Count<N>) -> Result<Self, crate::alloc::Error> {
        Self::try_shape(tagged::Domain::group(capacity))
    }
}

impl<T, Tag, const MAX: u32, H: depot::raw::IndexedHook, const N: usize, C: depot::raw::Count>
    Slab<T, Tag, MAX, H, N, C>
{
    pub fn try_from(capacity: C) -> Result<Self, crate::alloc::Error> {
        let () = Index::<N>::VALID;
        let shape = tagged::Domain::<[H::Head; N], C>::new(capacity);
        Self::try_shape(shape)
    }

    fn try_shape(shape: tagged::Domain<[H::Head; N], C>) -> Result<Self, crate::alloc::Error> {
        Ok(Self {
            block: depot::raw::IndexedBlock::try_new(shape)?,
            chain: H::Chain::default(),
        })
    }

    /// Returns physical capacity, including slots whose generations have retired.
    pub fn capacity(&self) -> C {
        self.block.shape.capacity()
    }

    pub fn len(&self) -> usize {
        self.block.state().len as usize
    }

    /// Returns slots available for admission, excluding occupied and retired slots.
    pub fn available(&self) -> usize {
        self.block.state().available as usize
    }

    pub fn vacant(&mut self) -> Option<Vacant<'_, T, Tag, MAX, H, N, C>> {
        let index = self.block.claim_one()?;
        Some(Vacant {
            core: self,
            index,
            phase: phase::Vacant,
        })
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn is_full(&self) -> bool {
        self.available() == 0
    }

    pub fn try_entry(
        &mut self,
        key: key::Handle<Tag, MAX, links::Index>,
    ) -> Result<Slot<'_, T, Tag, MAX, H, N, C>, slab::Error<Tag, MAX, C>> {
        let index = sealed::live(&self.block, key)?;
        Ok(Slot { core: self, index })
    }
}

impl<T, Tag, const MAX: u32, C: depot::raw::Count> Slab<T, Tag, MAX, links::Hook, 0, C> {
    pub fn pop_front(&mut self) -> Option<T> {
        Some(sealed::pop(self)?.into_spare().0)
    }

    pub fn entry(
        &mut self,
        key: key::Handle<Tag, MAX, links::Index>,
    ) -> Option<Slot<'_, T, Tag, MAX, links::Hook, 0, C>> {
        self.try_entry(key).ok()
    }

    pub fn front_pair(&self) -> Option<(key::Handle<Tag, MAX, links::Index>, &T)> {
        sealed::front(&self.block, &self.chain)
    }
}

impl<T, Tag, const MAX: u32, const N: usize, C: depot::raw::Count>
    Slab<T, Tag, MAX, tagged::raw::Hook, N, C>
{
    pub fn select<I, const M: usize>(
        &mut self,
        order: [(Index<N>, I); M],
    ) -> Option<(I, Slot<'_, T, Tag, MAX, tagged::raw::Hook, N, C>)> {
        let (_, item, slot) = Slot::select(self, order)?;
        Some((item, slot))
    }

    pub fn front_pair(&self, lane: Index<N>) -> Option<(key::Handle<Tag, MAX, links::Index>, &T)> {
        sealed::front(&self.block, lane.get(self.block.heads()))
    }

    pub fn drain(&mut self, lane: Index<N>) -> Drain<'_, T, Tag, MAX, N, C> {
        let head = lane.get(self.block.heads());
        let next = head.first();
        head.set_first(None);
        head.set_last(None);
        Drain {
            core: self,
            next,
            endpoint: links::Index::from(lane.position()).endpoint(),
        }
    }
}

const _: () = {
    assert!(mem::size_of::<depot::raw::IndexedState>() == 4 * mem::size_of::<u32>());
    assert!(
        mem::size_of::<depot::raw::IndexedMeta<{ u32::MAX }, links::Hook>>()
            == 3 * mem::size_of::<u32>()
    );
    assert!(
        mem::align_of::<depot::raw::IndexedMeta<{ u32::MAX }, links::Hook>>()
            == mem::align_of::<links::raw::Chain<()>>()
    );
    assert!(mem::size_of::<Slab<u64, (), { u32::MAX }>>() == 4 * mem::size_of::<usize>());
};
