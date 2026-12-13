use std::{marker, num::NonZero};

use crate::{
    alloc,
    base::num,
    depot::index::{self, bitmap, set},
};

/// A bounded position retaining its original shared or exclusive source.
pub struct Entry<S, Tag = (), Raw = usize, const N: usize = 1, P = ()> {
    pub(in crate::depot::index) row:
        bitmap::raw::Row<set::Planes<S, index::Domain<Tag, Raw>, N>, P>,
}

impl<S: Copy, Tag, Raw, const N: usize> Clone for Entry<S, Tag, Raw, N> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<S: Copy, Tag, Raw, const N: usize> Copy for Entry<S, Tag, Raw, N> {}

impl<S, Tag, Raw: num::raw::Word, const N: usize> Entry<S, Tag, Raw, N, set::Id<N>>
where
    S: crate::depot::raw::SetSource<Tag, Raw, N>,
{
    pub fn take_front(source: S, plane: set::Id<N>) -> Option<Self> {
        let row = bitmap::raw::Row::take(set::Planes::new(source), plane, None)?;
        Some(Self { row })
    }

    pub fn restore(self) {
        self.row.update::<true>(self.row.plane());
    }
}

impl<S, Tag, Raw: num::raw::Word, const N: usize, P> Entry<S, Tag, Raw, N, P>
where
    S: crate::depot::raw::SetSource<Tag, Raw, N>,
{
    pub fn index(&self) -> index::Ordinal<Tag, Raw> {
        // SAFETY: the row retains the exact domain whose last offset fits Raw::MAX.
        let raw = unsafe { Raw::from_offset(self.row.index()) };
        index::Ordinal::new(raw)
    }
}

impl<Tag, Raw: num::raw::Word, const N: usize> Entry<&set::State<Tag, Raw, N>, Tag, Raw, N> {
    pub fn set(self, plane: set::Id<N>) {
        self.row.update::<true>(plane);
    }
    pub fn clear(self, plane: set::Id<N>) {
        self.row.update::<false>(plane);
    }
}

pub struct Fixed<const K: usize>;

impl<Tag, Raw, const N: usize, const K: usize>
    Entry<&set::State<Tag, Raw, N, Fixed<K>>, Tag, Raw, N, set::Id<N>>
{
    pub(in crate::depot) const fn position(&self) -> NonZero<u32> {
        self.row.position()
    }
}

impl<Tag, Raw: num::raw::Word, const N: usize, const K: usize> set::State<Tag, Raw, N, Fixed<K>> {
    pub fn try_fixed(initial: set::Id<N>) -> Result<Self, alloc::Error> {
        let Ok(domain) = index::Domain::try_new(K) else {
            return Err(alloc::Error::Overflow);
        };
        let state = set::State::try_disjoint(domain, initial)?;
        Ok(Self {
            block: state.block,
            mode: marker::PhantomData,
        })
    }
}

pub trait Exclusive {}

impl Exclusive for set::Disjoint {}
impl<const K: usize> Exclusive for Fixed<K> {}

impl<Tag, Raw: num::raw::Word, const N: usize, M: Exclusive>
    Entry<&set::State<Tag, Raw, N, M>, Tag, Raw, N, set::Id<N>>
{
    pub fn insert(self, target: set::Id<N>) {
        self.row.update::<true>(target);
    }
}

impl<'a, Tag, Raw, const N: usize> Entry<&'a set::State<Tag, Raw, N>, Tag, Raw, N, set::Id<N>> {
    pub fn into_entry(self) -> Entry<&'a set::State<Tag, Raw, N>, Tag, Raw, N> {
        Entry {
            row: self.row.into_plain(),
        }
    }
}

const _: () = {
    assert!(size_of::<Entry<&'_ set::State<(), u16, 5>, (), u16, 5>>() == 2 * size_of::<usize>());
    assert!(
        size_of::<Entry<&'_ set::State<(), u16, 2, set::Disjoint>, (), u16, 2, set::Id<2>>>()
            == 2 * size_of::<usize>()
    );
    assert!(
        size_of::<Entry<&'_ mut set::State<(), u16, 2>, (), u16, 2, set::Id<2>>>()
            == 2 * size_of::<usize>()
    );
};
