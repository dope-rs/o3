use crate::depot::queue::round::sealed::ranked::{Policy, Table, planes::Order};
use crate::{
    alloc,
    depot::{self, queue::links},
};
use std::{
    alloc::{Layout, LayoutError},
    marker::PhantomData,
    mem,
    num::NonZero,
    ops::ControlFlow,
    ptr::NonNull,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Part {
    Values,
    Nodes,
    Heads,
    Words,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Error {
    Array {
        part: Part,
        len: usize,
        source: LayoutError,
    },
    Join {
        part: Part,
        source: LayoutError,
    },
}

pub(super) fn array<T>(len: usize, part: Part) -> Result<Layout, Error> {
    Layout::array::<T>(len).map_err(|source| Error::Array { part, len, source })
}

pub(super) fn append<T>(layout: &mut Layout, len: usize, part: Part) -> Result<usize, Error> {
    let (next, offset) = layout
        .extend(array::<T>(len, part)?)
        .map_err(|source| Error::Join { part, source })?;
    *layout = next;
    Ok(offset)
}

pub struct Plan<P: Policy, const BYTES: usize, const ALIGN: usize> {
    count: NonZero<u32>,
    layout: Layout,
    offsets: <P::Order as Order>::Offsets,
}

impl<P: Policy, const BYTES: usize, const ALIGN: usize> Copy for Plan<P, BYTES, ALIGN> {}

impl<P: Policy, const BYTES: usize, const ALIGN: usize> Clone for Plan<P, BYTES, ALIGN> {
    fn clone(&self) -> Self {
        *self
    }
}

pub struct Install<L>(pub(super) NonNull<u8>, pub(super) L);

pub struct Fill<T, P: Policy, S> {
    table: Table<T, P, S>,
    count: NonZero<u32>,
}

pub struct Vacant<T, P: Policy, S>(Fill<T, P, S>);

impl<P: Policy, const BYTES: usize, const ALIGN: usize> Plan<P, BYTES, ALIGN> {
    const fn admit<T>() {
        assert!(mem::size_of::<depot::raw::Node<T>>() == BYTES);
        assert!(mem::align_of::<depot::raw::Node<T>>() == ALIGN);
    }

    pub fn try_new<T>(count: NonZero<u32>, buckets: NonZero<u32>) -> Result<Self, Error> {
        const { Self::admit::<T>() };
        let slots = count.get() as usize;
        let mut layout = array::<depot::raw::Node<T>>(slots, Part::Values)?;
        let offsets = P::Order::layout(&mut layout, slots, buckets)?;
        Ok(Self {
            count,
            layout: layout.pad_to_align(),
            offsets,
        })
    }

    pub const fn size(&self) -> usize {
        self.layout.size()
    }

    pub fn try_allocate<U, S>(self, state: S) -> Result<Fill<U, P, S>, alloc::Error> {
        const { Self::admit::<U>() };
        let ptr = alloc::raw::Layout::<u8>::try_allocate(self.layout)?;
        Ok(Fill {
            count: self.count,
            table: Table {
                values: ptr.cast(),
                layout: self.layout,
                len: 0,
                order: P::Order::install(Install(ptr, self.offsets)),
                pending: links::raw::Cycle::new(),
                state,
                thread: PhantomData,
            },
        })
    }
}

impl<T, P: Policy, S> Fill<T, P, S> {
    pub fn next(self) -> ControlFlow<Table<T, P, S>, Vacant<T, P, S>> {
        if self.table.len == self.count.get() {
            return ControlFlow::Break(self.table);
        }
        ControlFlow::Continue(Vacant(self))
    }
}

impl<T, P: Policy, S> Vacant<T, P, S> {
    pub fn insert(self, value: T) -> Fill<T, P, S> {
        let Self(mut fill) = self;
        let table = &mut fill.table;
        let index = unsafe { links::Index::new_raw(table.len) };
        unsafe {
            table
                .values
                .add(index.get())
                .write(depot::raw::Node::vacant(value, index, None));
        }
        table.order.initialize(super::Position(index));
        table.len += 1;
        fill
    }
}
