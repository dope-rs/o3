use std::marker::PhantomData;

use crate::{
    alloc,
    base::num::bounded,
    depot::{
        self, Bounds,
        arena::slab::sibling::{Row, sealed::columns},
        capacity::Count,
        queue::{
            indexed::{exact, fifo},
            links,
        },
    },
};

type Brand<'d, P> = PhantomData<*mut (&'d (), P)>;

#[repr(transparent)]
pub struct Pending<T, const MAX: u32>(fifo::raw::Store<(), T, 1, ()>);

#[repr(transparent)]
pub struct Shared<'d, P, const MAX: u32, C = ()> {
    pub(super) column: C,
    pub(super) brand: Brand<'d, P>,
}

#[repr(transparent)]
#[derive(Debug)]
pub struct Key<'d, P, const MAX: u32>(bounded::raw::NonZeroU32<1, MAX>, Brand<'d, P>);

impl<P, const MAX: u32> Copy for Key<'_, P, MAX> {}

impl<P, const MAX: u32> Clone for Key<'_, P, MAX> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<P, const MAX: u32> Key<'_, P, MAX> {
    pub(in crate::depot) unsafe fn new(index: links::Index) -> Self {
        Self(
            unsafe { bounded::raw::NonZeroU32::from_proven(index.position()) },
            PhantomData,
        )
    }

    pub const fn position(self) -> bounded::raw::NonZeroU32<1, MAX> {
        self.0
    }

    pub(in crate::depot) fn link(self) -> links::Index {
        self.0.nonzero().into()
    }
}

impl<T: alloc::Blank, const MAX: u32> Pending<T, MAX> {
    pub fn try_new(count: bounded::raw::U32<1, MAX>) -> Result<Self, alloc::Error> {
        fifo::raw::Store::try_count(Count::new(count.get())).map(Self)
    }
}

impl<T, const MAX: u32> columns::Width for Pending<T, MAX> {
    fn check(&mut self, count: usize) -> Result<(), Bounds> {
        columns::check(count, self.0.capacity())
    }
}

#[repr(transparent)]
pub struct Admitted<'a, 'd, P, const MAX: u32, C>(Row<'a, C>, Brand<'d, P>);

impl<'d, P, const MAX: u32, C> Admitted<'_, 'd, P, MAX, C> {
    pub fn key(&self) -> Key<'d, P, MAX> {
        unsafe { Key::new(links::Index::new_raw(self.0.index)) }
    }
}

impl<P, const MAX: u32, I: depot::raw::Compact> Admitted<'_, '_, P, MAX, fifo::List<(), I>> {
    pub fn entry(&mut self) -> exact::Entry<'_, (), I> {
        self.0.entry()
    }
}

impl<'a, 'd, P, const MAX: u32, A, C> Row<'a, (A, (Shared<'d, P, MAX>, C))> {
    pub fn split_shared(self) -> (Admitted<'a, 'd, P, MAX, A>, Row<'a, C>) {
        let (first, others) = self.split();
        (Admitted(first, PhantomData), others.split().1)
    }
}

impl<'d, P, const MAX: u32, A, B> Shared<'d, P, MAX, (A, B)> {
    pub fn split(self) -> (Shared<'d, P, MAX, A>, Shared<'d, P, MAX, B>) {
        let Self {
            column: (a, b),
            brand,
        } = self;
        (Shared { column: a, brand }, Shared { column: b, brand })
    }
}

impl<'d, P, const MAX: u32, C> Shared<'d, P, MAX, Option<C>> {
    pub fn some(self) -> Option<Shared<'d, P, MAX, C>> {
        Some(Shared {
            column: self.column?,
            brand: self.brand,
        })
    }
}

impl<'d, P, const MAX: u32, C> Shared<'d, P, MAX, C> {
    pub fn get(&self) -> &C {
        &self.column
    }

    pub fn row(&mut self, key: Key<'d, P, MAX>) -> Row<'_, C> {
        Row {
            column: &mut self.column,
            index: key.link().raw(),
        }
    }
}

impl<'d, P, const MAX: u32, T> Shared<'d, P, MAX, Pending<T, MAX>> {
    pub fn entry(&self, key: Key<'d, P, MAX>) -> fifo::raw::Entry<'_, (), T, 1, ()> {
        unsafe { fifo::raw::Entry::at(&self.column.0, key.link()) }
    }

    pub fn is_empty(&self) -> bool {
        self.column.0.queue::<0>().is_empty()
    }

    pub fn pop(&self) -> Option<(Key<'d, P, MAX>, &T)> {
        let (entry, ()) = self.column.0.queue::<0>().next()?;
        Some((unsafe { Key::new(entry.position()) }, entry.state()))
    }
}

const _: () = {
    assert!(size_of::<Shared<'_, (), 1>>() == 0);
    assert!(size_of::<Option<Key<'_, (), 1>>>() == size_of::<u32>());
};
