use std::{marker, mem, ops, ptr, slice};

use crate::alloc::{self, array};
pub(crate) use site::Site;

mod site;

/// Owns a completely initialized array and its exact allocation extent.
#[must_use]
#[derive(Debug)]
#[repr(C)]
pub struct Block<T, E: alloc::raw::Extent, S = ()> {
    pub(in crate::alloc::array) extent: E,
    pub(in crate::alloc::array) state: S,
    pub(in crate::alloc::array) pointer: ptr::NonNull<T>,
}

impl<T, E: alloc::raw::Extent, S> Block<mem::MaybeUninit<T>, E, S> {
    pub fn try_new(extent: E, state: S) -> Result<Self, alloc::Error> {
        Ok(array::Plan::try_new(extent)?.try_allocate(state)?)
    }

    pub fn repeat(mut self, value: T) -> Block<T, E, S>
    where
        T: Copy,
    {
        self.fill(mem::MaybeUninit::new(value));
        self.settle(array::raw::Filled(marker::PhantomData))
    }

    pub fn defaults(mut self) -> Block<T, E, S>
    where
        T: Default,
    {
        self.fill_with(|| mem::MaybeUninit::new(T::default()));
        self.settle(array::raw::Filled(marker::PhantomData))
    }
}

impl<T, E: alloc::raw::Extent, S> Site for Block<mem::MaybeUninit<T>, E, S> {
    type Item = T;
    type Place = ptr::NonNull<T>;
    type Full = Block<T, E, S>;

    fn extent(&self) -> usize {
        self.extent.len()
    }

    fn place(&mut self) -> ptr::NonNull<T> {
        self.pointer.cast()
    }

    fn settle(self, _: array::raw::Filled<Self>) -> Block<T, E, S> {
        let block = mem::ManuallyDrop::new(self);
        Block {
            extent: block.extent,
            state: unsafe { ptr::read(&block.state) },
            pointer: block.pointer.cast(),
        }
    }
}

impl<T, E: alloc::raw::Extent, S> Block<T, E, S> {
    pub const fn empty(state: S) -> Self
    where
        E: alloc::raw::Empty,
    {
        Self {
            extent: E::EMPTY,
            state,
            pointer: ptr::NonNull::dangling(),
        }
    }

    pub const fn extent(&self) -> &E {
        &self.extent
    }

    pub const fn state(&self) -> &S {
        &self.state
    }

    pub fn state_mut(&mut self) -> &mut S {
        &mut self.state
    }

    pub const fn as_ptr(&self) -> *const T {
        self.pointer.as_ptr()
    }

    pub fn as_mut_ptr(&mut self) -> *mut T {
        self.pointer.as_ptr()
    }

    /// Exclusively borrows the state and its disjoint initialized backing.
    pub fn parts_mut(&mut self) -> (&mut S, &mut [T]) {
        // SAFETY: admission proves this exact array layout, and construction
        // initializes every T; the backing is disjoint from the inline state.
        let values = unsafe { slice::from_raw_parts_mut(self.pointer.as_ptr(), self.extent.len()) };
        (&mut self.state, values)
    }
}

impl<T> Block<T, usize, ()> {
    pub fn into_boxed(self) -> Box<[T]> {
        // SAFETY: the unit-state block transfers its entire initialized allocation,
        // including the aligned empty representation, to its matching Box layout.
        unsafe { Box::from_raw(into_slice(self)) }
    }

    /// Transfers the initialized allocation without copying its elements.
    pub fn into_vec(self) -> Vec<T> {
        self.into_boxed().into_vec()
    }
}

fn into_slice<T>(block: Block<T, usize, ()>) -> *mut [T] {
    let block = mem::ManuallyDrop::new(block);
    ptr::slice_from_raw_parts_mut(block.pointer.as_ptr(), block.extent)
}

impl<T> Block<mem::MaybeUninit<T>, usize> {
    pub(in crate::alloc::array) fn spare(self) -> Vec<T> {
        let slice = into_slice(self);
        // SAFETY: the whole typed allocation is spare capacity with zero published elements.
        unsafe { Vec::from_raw_parts(slice.cast(), 0, slice.len()) }
    }
}

impl<T, E: alloc::raw::Extent, S> ops::Deref for Block<T, E, S> {
    type Target = [T];

    fn deref(&self) -> &Self::Target {
        // SAFETY: construction proves that every element is initialized and
        // owned under this exact immutable extent and validated layout.
        unsafe { slice::from_raw_parts(self.pointer.as_ptr(), self.extent.len()) }
    }
}

impl<T, E: alloc::raw::Extent, S> ops::DerefMut for Block<T, E, S> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.parts_mut().1
    }
}

impl<T, E: alloc::raw::Extent, S> Drop for Block<T, E, S> {
    fn drop(&mut self) {
        // SAFETY: this owner transfers its initialized slice and exact standard allocation once.
        unsafe {
            drop(Box::from_raw(ptr::slice_from_raw_parts_mut(
                self.pointer.as_ptr(),
                self.extent.len(),
            )));
        }
    }
}

impl<T, E: alloc::raw::Extent, S> Block<mem::MaybeUninit<T>, E, S> {
    /// # Safety
    /// Every element is initialized and this owner retains its exact drop obligation.
    pub unsafe fn assume_init(self) -> Block<T, E, S> {
        self.settle(array::raw::Filled(marker::PhantomData))
    }

    /// # Safety
    /// Runs fit disjoint allocations and transfer all initialization exactly once.
    /// Spare has no borrows or destructors; restore indices before reusing the owner.
    pub unsafe fn relocate<const N: usize>(
        &mut self,
        mut spare: Block<mem::MaybeUninit<T>, E>,
        runs: [(usize, usize, usize); N],
    ) {
        for (start, target, len) in runs {
            if len != 0 && mem::size_of::<T>() != 0 {
                // SAFETY: the retained relocation admits these complete disjoint runs.
                unsafe {
                    ptr::copy_nonoverlapping(
                        self.as_mut_ptr().add(start),
                        spare.as_mut_ptr().add(target),
                        len,
                    );
                }
            }
        }
        mem::swap(&mut self.extent, &mut spare.extent);
        mem::swap(&mut self.pointer, &mut spare.pointer);
    }
}
