use crate::alloc;
use crate::depot::{
    arena::slab::{
        self, Plane, entries,
        key::{self, cycle::Policy},
    },
    capacity::Count,
    queue::links,
};
use std::{cell::Cell, mem, slice};

type Memory<T, const MAX: u32, M> = alloc::raw::Block<slab::Shape<T, MAX, M>, Cell<u32>>;

/// The heap allocation and its initialized slot prefix. Eager storage needs no counter.
pub struct Slots<T, const MAX: u32, M: entries::Mode, P> {
    memory: Memory<T, MAX, M>,
    prefix: P,
}

impl<T, const MAX: u32, M: entries::Mode, P> entries::Sealed for Slots<T, MAX, M, P> {}

impl<T, const MAX: u32, M: entries::Mode, P> Slots<T, MAX, M, P> {
    fn allocate(cap: Count) -> Result<Memory<T, MAX, M>, alloc::Error> {
        const { assert!(!mem::needs_drop::<slab::Slot<T, MAX, M>>()) };
        let _ = const { key::Generation::<MAX>::MIN };
        let memory = alloc::raw::Uninit::try_new(slab::Shape::<T, MAX, M>::new(cap)?)?;
        // SAFETY: the root is MaybeUninit<Slot>, the tail is Cell<MaybeUninit<u32>>,
        // and both auxiliary planes are unit. None require initialization writes.
        Ok(unsafe { memory.finish(Cell::new(0), ()) })
    }

    pub(in crate::depot::arena::slab) fn remaining(&self) -> Count {
        Count::new(
            self.memory
                .extent()
                .count
                .raw()
                .wrapping_sub(self.memory.state.get()),
        )
    }

    pub(in crate::depot::arena::slab) fn refusal(&self) -> slab::Vacancy {
        let retired = self.memory.state.get();
        if retired != 0 && retired == self.memory.extent().count.raw() {
            slab::Vacancy::IdentityExhausted
        } else {
            slab::Vacancy::Full
        }
    }
}

impl<T, const MAX: u32, M: entries::Mode> slab::HeapPlane<T, MAX, M> for Slots<T, MAX, M, ()> {
    fn try_alloc<const N: usize>(cap: Count) -> Result<Self, alloc::Error> {
        let mut memory = Self::allocate(cap)?;
        let epoch: <M::Cycle as Policy>::Stored<MAX> = Default::default();
        for (index, slot) in memory.as_mut().iter_mut().enumerate() {
            slot.write(slab::raw::Core::<T, MAX, M, N>::slot(
                index,
                cap.get(),
                epoch,
            ));
        }
        Ok(Self { memory, prefix: () })
    }
}

impl<T, const MAX: u32, M: entries::Mode> slab::HeapPlane<T, MAX, M>
    for Slots<T, MAX, M, Cell<u32>>
{
    fn try_alloc<const N: usize>(cap: Count) -> Result<Self, alloc::Error> {
        Ok(Self {
            memory: Self::allocate(cap)?,
            prefix: Cell::new(0),
        })
    }
}

trait Prefix {
    fn partial(&self) -> Option<&Cell<u32>>;
}

impl Prefix for () {
    fn partial(&self) -> Option<&Cell<u32>> {
        None
    }
}

impl Prefix for Cell<u32> {
    fn partial(&self) -> Option<&Cell<u32>> {
        Some(self)
    }
}

impl<T, const MAX: u32, M: entries::Mode, P: Prefix> Plane<T, MAX, M> for Slots<T, MAX, M, P> {
    fn retired(&self) -> Option<&Cell<u32>> {
        Some(&self.memory.state)
    }

    fn count(&self) -> Count {
        self.memory.extent().count
    }

    fn tail(&self) -> &[Cell<mem::MaybeUninit<u32>>] {
        self.memory.tail()
    }

    fn as_ref(&self) -> &[slab::Slot<T, MAX, M>] {
        // SAFETY: eager construction initialized all slots; lazy publication follows each write.
        unsafe { slice::from_raw_parts(self.memory.as_ptr().cast(), self.built() as usize) }
    }

    fn built(&self) -> u32 {
        match self.prefix.partial() {
            Some(prefix) => prefix.get(),
            None => self.count().raw(),
        }
    }

    fn push(&self, slot: slab::Slot<T, MAX, M>) -> Option<links::Index> {
        let prefix = self.prefix.partial()?;
        let index = prefix.get();
        if index >= self.count().raw() {
            return None;
        }
        // SAFETY: write exactly the unpublished next slot before extending the initialized prefix.
        unsafe {
            self.memory
                .as_ptr()
                .add(index as usize)
                .write(mem::MaybeUninit::new(slot))
        };
        prefix.set(index + 1);
        // SAFETY: this index is below the allocation's u32 count, so it is not the sentinel.
        Some(unsafe { links::Index::new_raw(index) })
    }
}
