use std::marker;

use crate::{
    alloc,
    depot::{capacity, heap, index::Position},
};

#[repr(transparent)]
pub struct Capacity<E, I, R, C = capacity::Count, const INDEXED: bool = false> {
    count: C,
    shape: Domain<E, I, R>,
}

impl<E, I, R, C: Copy, const INDEXED: bool> Clone for Capacity<E, I, R, C, INDEXED> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<E, I, R, C: Copy, const INDEXED: bool> Copy for Capacity<E, I, R, C, INDEXED> {}

impl<E, I, R, C: alloc::raw::Extent, const INDEXED: bool> Capacity<E, I, R, C, INDEXED> {
    pub const fn count(self) -> C {
        self.count
    }

    fn overflow(capacity: C, plane: heap::Plane, error: alloc::Overflow) -> heap::Error<C> {
        use std::alloc::Layout;

        heap::Error::Layout {
            capacity,
            plane,
            entries: Layout::new::<E>(),
            positions: Layout::new::<I>(),
            residents: Layout::new::<R>(),
            error,
        }
    }
}

impl<E, I: Position, R, C: alloc::raw::Extent, const INDEXED: bool> Capacity<E, I, R, C, INDEXED> {
    pub fn try_new(count: C) -> Result<Self, heap::Error<C>> {
        use alloc::raw::Rows;

        let maximum = <I as crate::depot::raw::Word>::MAX;
        if count.len() > maximum.get() {
            return Err(heap::Error::Capacity {
                requested: count,
                maximum,
            });
        }
        if count.len() > Self::ROOT_MAX {
            return Err(Self::overflow(count, heap::Plane::Entries, alloc::Overflow));
        }
        if count.len() > Self::MAX {
            return Err(Self::overflow(
                count,
                heap::Plane::Positions,
                alloc::Overflow,
            ));
        }
        if count.len() > Self::EXTRA_MAX {
            return Err(Self::overflow(
                count,
                heap::Plane::Residents,
                alloc::Overflow,
            ));
        }
        Ok(Self {
            count,
            shape: marker::PhantomData,
        })
    }
}

unsafe impl<E, I: Copy, R, C: alloc::raw::Extent, const INDEXED: bool> alloc::raw::Shape
    for Capacity<E, I, R, C, INDEXED>
{
    type Root = E;
    type Tail = I;
    type Extra = R;
    type Last = ();

    fn len(&self) -> usize {
        self.count.len()
    }
}

unsafe impl<E, I: Copy, R, C: alloc::raw::Extent, const INDEXED: bool> alloc::raw::Rows
    for Capacity<E, I, R, C, INDEXED>
{
}

type Domain<E, I, R> = marker::PhantomData<fn() -> (E, I, R)>;
