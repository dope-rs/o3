//! Fixed-domain sets with retained bounds and membership ownership.

use std::{array::from_fn, marker};

pub use id::Id;
pub use sealed::entry::{Entry, Fixed};
pub use sealed::records::{Pair, Pairs};

use crate::{
    alloc::{self, array},
    base::num,
    depot::{
        Bounds, index,
        index::{bitmap, set},
    },
};

mod id;
mod sealed;
pub(super) use sealed::Planes;

pub struct State<Tag = (), Raw = usize, const N: usize = 1, M = set::Planar> {
    block: array::raw::Block<bitmap::Word, Planes<bitmap::Shape, index::Domain<Tag, Raw>, N>>,
    mode: marker::PhantomData<fn(M) -> M>,
}

impl<Tag, Raw: num::raw::Word, const N: usize, M> State<Tag, Raw, N, M> {
    pub const fn capacity(&self) -> usize {
        self.block.extent().shape().capacity()
    }

    pub fn is_empty(&self, id: set::Id<N>) -> bool {
        bitmap::Access::is_empty(&Planes::new(self), id)
    }

    pub fn contains(&self, id: set::Id<N>, index: index::Ordinal<Tag, Raw>) -> bool {
        bitmap::raw::Row::try_new(Planes::new(self), index.offset())
            .is_ok_and(|row| row.contains(id))
    }

    pub fn take_from(
        &self,
        id: set::Id<N>,
        start: index::Ordinal<Tag, Raw>,
    ) -> Option<set::Entry<&Self, Tag, Raw, N, set::Id<N>>> {
        let row = bitmap::raw::Row::take(Planes::new(self), id, Some(start.offset()))?;
        Some(set::Entry { row })
    }
}

const _: () = assert!(std::mem::size_of::<State<(), u16, 5>>() == 2 * std::mem::size_of::<usize>());

/// Independently addressable membership planes.
pub struct Planar;

impl<Tag, Raw: num::raw::Word, const N: usize> set::State<Tag, Raw, N> {
    pub fn try_new(
        domain: index::Domain<Tag, Raw>,
        fill: [bitmap::Fill; N],
    ) -> Result<Self, alloc::Error> {
        let block = Planes::try_new(domain)?.try_allocate(fill)?;
        Ok(Self {
            block,
            mode: marker::PhantomData,
        })
    }

    /// Clears every plane and cursor in one pass over the packed storage.
    pub fn clear(&self) {
        for word in self.block.as_ref() {
            word.value.set(0);
        }
    }

    /// Checks the row once and retains this storage borrow for subsequent updates.
    pub fn try_entry(
        &self,
        index: index::Ordinal<Tag, Raw>,
    ) -> Result<set::Entry<&Self, Tag, Raw, N>, Bounds> {
        let row = bitmap::raw::Row::try_new(Planes::new(self), index.offset())?;
        Ok(set::Entry { row })
    }

    pub fn find(
        &self,
        plane: set::Id<N>,
        start: index::Ordinal<Tag, Raw>,
    ) -> Option<set::Entry<&Self, Tag, Raw, N>> {
        let row = bitmap::Access::find(Planes::new(self), plane, start.offset())?;
        Some(set::Entry { row })
    }
}

/// Disjoint membership planes with affine removed memberships.
pub struct Disjoint;

impl<Tag, Raw: num::raw::Word, const N: usize> set::State<Tag, Raw, N, Disjoint> {
    pub fn try_disjoint(
        domain: index::Domain<Tag, Raw>,
        initial: set::Id<N>,
    ) -> Result<Self, alloc::Error> {
        let fill = from_fn(|id| {
            if id == initial.offset() {
                bitmap::Fill::Full
            } else {
                bitmap::Fill::Empty
            }
        });
        let block = Planes::try_new(domain)?.try_allocate(fill)?;
        Ok(Self {
            block,
            mode: marker::PhantomData,
        })
    }
}

const _: () = assert!(
    std::mem::size_of::<set::State<(), u16, 2, Disjoint>>() == 2 * std::mem::size_of::<usize>()
);
