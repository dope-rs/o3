use std::{alloc::Layout, marker, mem, ptr};

use crate::{
    alloc,
    depot::{capacity, heap, index::Position},
};

mod planes;

type Planes<E, I, R> = marker::PhantomData<fn() -> (E, I, R)>;

#[repr(transparent)]
pub struct Capacity<E, I, R, C = capacity::Count, const INDEXED: bool = false> {
    count: C,
    shape: Planes<E, I, R>,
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
}

impl<E, I: Position, R, C: alloc::raw::Extent, const INDEXED: bool> Capacity<E, I, R, C, INDEXED> {
    pub fn try_new(count: C) -> Result<Self, heap::Error<C>> {
        use alloc::raw::Rows;

        let maximum = I::MAX;
        let len = count.len();
        if len <= maximum.get().min(Self::EXTRA_MAX) {
            return Ok(Self {
                count,
                shape: marker::PhantomData,
            });
        }
        if len > maximum.get() {
            return Err(heap::Error::Capacity {
                requested: count,
                maximum,
            });
        }
        let plane = if len > Self::ROOT_MAX {
            heap::Plane::Entries
        } else if len > Self::MAX {
            heap::Plane::Positions
        } else {
            heap::Plane::Residents
        };
        Err(heap::Error::Layout {
            capacity: count,
            plane,
            entries: Layout::new::<E>(),
            positions: Layout::new::<I>(),
            residents: Layout::new::<R>(),
            error: alloc::Overflow,
        })
    }

    pub(in crate::depot::heap) fn try_allocate(
        self,
    ) -> Result<alloc::raw::Uninit<Self>, heap::Error<C>> {
        alloc::raw::Uninit::try_new(self).map_err(move |error| heap::Error::Allocation {
            capacity: self.count(),
            layout: alloc::raw::Shape::layout(&self),
            error,
        })
    }

    fn uninit(self) -> Result<alloc::raw::Uninit<Self>, heap::Error<C>> {
        let mut memory = self.try_allocate()?;
        memory.planes_mut().1.fill(mem::MaybeUninit::new(I::NONE));
        Ok(memory)
    }

    pub fn allocate(self) -> Result<alloc::raw::Block<Self, u32>, heap::Error<C>> {
        let memory = self.uninit()?;
        // SAFETY: the reverse plane is initialized; the dense prefix is empty.
        Ok(unsafe { memory.finish(0, ()) })
    }

    pub fn repeat(
        self,
        resident: R,
    ) -> Result<alloc::raw::Block<Self, u32, ptr::NonNull<R>>, heap::Error<C>>
    where
        R: Copy,
    {
        let mut memory = self.uninit()?;
        let values = memory.planes_mut().2;
        values.fill(mem::MaybeUninit::new(resident));
        let values = ptr::NonNull::from(values).cast();
        // SAFETY: both complete planes are initialized; Copy values require no Drop.
        Ok(unsafe { memory.finish(0, values) })
    }
}

impl<K: crate::depot::raw::Address, P, R, C: alloc::raw::Extent, X, const INDEXED: bool>
    alloc::raw::Block<Capacity<(K, P), u32, R, C, INDEXED>, u32, X>
{
    /// # Safety
    /// State retains this block's admitted initialized heap prefix.
    pub unsafe fn heap_first(&self) -> Option<&(K, P)> {
        if self.state == 0 {
            None
        } else {
            Some(unsafe { self.heap_value(0) })
        }
    }

    /// # Safety
    /// The reverse plane is initialized and key belongs to its admitted index domain.
    pub unsafe fn position(&self, key: K) -> u32 {
        unsafe { *self.tail().get_unchecked(key.index()) }
    }

    /// # Safety
    /// Position belongs to this block's initialized heap prefix.
    pub unsafe fn heap_value(&self, position: usize) -> &(K, P) {
        unsafe { self.as_ref().get_unchecked(position).assume_init_ref() }
    }
}

impl<K: crate::depot::raw::Address, P, R, C: alloc::raw::Extent, const INDEXED: bool>
    alloc::raw::Block<Capacity<(K, P), u32, R, C, INDEXED>, u32, ptr::NonNull<R>>
{
    /// # Safety
    /// Key belongs to this block's admitted, initialized resident plane.
    pub unsafe fn resident(&self, key: K) -> &R {
        unsafe { self.values().get_unchecked(key.index()) }
    }

    /// # Safety
    /// Key belongs to this block's admitted, initialized resident plane.
    pub unsafe fn resident_mut(&mut self, key: K) -> &mut R {
        unsafe { self.values_mut().get_unchecked_mut(key.index()) }
    }
}
