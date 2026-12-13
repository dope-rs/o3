use std::{num::NonZero, ops};

use crate::{
    buffer::{
        self,
        pool::{self, owners, packed::Records},
        storage::{Shared, range},
    },
    mem::Rejected,
};

type Slot = (NonZero<u32>, u32);
type Frozen = pool::Span<owners::Plain, pool::Owned, pool::Frozen>;

#[derive(Debug)]
struct Slots<const N: usize, const M: usize> {
    optional: [Option<Slot>; N],
    fixed: [Slot; M],
}

#[derive(Debug)]
pub struct Select<S, const N: usize, const M: usize = 0> {
    source: S,
    slots: Slots<N, M>,
}

const _: () = {
    assert!(usize::BITS >= 64);
    assert!(size_of::<Option<Slot>>() == 8);
    assert!(size_of::<Select<&[u8], 2>>() == 4 * size_of::<usize>());
    assert!(size_of::<Select<&[u8], 1, 1>>() == size_of::<Select<&[u8], 2>>());
};

fn bounds((first, len): Slot) -> ops::Range<usize> {
    let start = (first.get() - 1) as usize;
    start..start + len as usize
}

impl<const N: usize, const M: usize> Slots<N, M> {
    fn bind<S>(self, source: S) -> Select<S, N, M> {
        Select {
            source,
            slots: self,
        }
    }
}

impl<S, const N: usize, const M: usize> Select<S, N, M> {
    pub const fn source(&self) -> &S {
        &self.source
    }

    pub fn into_source(self) -> S {
        self.source
    }

    pub const fn slot<const I: usize>(&self) -> Option<Slot> {
        const { assert!(I < N) };
        self.slots.optional[I]
    }

    pub const fn extent<const I: usize>(&self) -> Slot {
        const { assert!(I < M) };
        self.slots.fixed[I]
    }
}

impl<S: buffer::raw::Source, const N: usize> Select<S, N> {
    pub fn try_new(source: S, slots: [Option<Slot>; N]) -> Result<Self, Rejected<S, range::Error>> {
        Self::try_both(source, slots, [])
    }
}

impl<S: buffer::raw::Source, const N: usize, const M: usize> Select<S, N, M> {
    pub fn try_both(
        source: S,
        optional: [Option<Slot>; N],
        fixed: [Slot; M],
    ) -> Result<Self, Rejected<S, range::Error>> {
        let len = source.as_ref().len();
        let mut ranges = optional.iter().flatten().chain(&fixed).copied().map(bounds);
        if let Some(range) = ranges.find(|range| range.end > len) {
            return Err(Rejected::new(source, range::Error::new(range, len)));
        }
        Ok(Slots { optional, fixed }.bind(source))
    }

    pub fn view<const I: usize>(&self) -> Option<buffer::View<'_, S>> {
        let range = bounds(self.slot::<I>()?);
        Some(unsafe { self.source.view(range) })
    }

    pub fn fixed<const I: usize>(&self) -> buffer::View<'_, S> {
        unsafe { self.source.view(bounds(self.extent::<I>())) }
    }
}

impl<'a, const N: usize, const M: usize> Select<&'a [u8], N, M> {
    pub fn get<const I: usize>(&self) -> Option<&'a [u8]> {
        let range = bounds(self.slot::<I>()?);
        Some(unsafe { self.source.get_unchecked(range) })
    }

    pub fn exact<const I: usize>(&self) -> &'a [u8] {
        unsafe { self.source.get_unchecked(bounds(self.extent::<I>())) }
    }
}

impl<S: buffer::raw::Freeze, const N: usize, const M: usize> Select<S, N, M> {
    pub fn freeze(self) -> Select<S::Output, N, M> {
        self.slots.bind(self.source.freeze())
    }
}

impl<const N: usize, const M: usize> Select<Records<Frozen>, N, M> {
    pub fn retain(self) -> Select<Records<Shared>, N, M> {
        self.slots.bind(self.source.retain())
    }
}

impl<const N: usize, const M: usize> From<Select<Frozen, N, M>> for Select<Shared, N, M> {
    fn from(fields: Select<Frozen, N, M>) -> Self {
        fields.slots.bind(fields.source.into_shared())
    }
}
