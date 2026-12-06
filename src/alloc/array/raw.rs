use std::{alloc::Layout, mem, ops, ptr, slice};

use crate::alloc::{self, array};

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

    /// Initializes the entire unpublished backing and transfers its ownership.
    pub fn init(mut self, make: impl FnMut(usize) -> T) -> Block<T, E, S> {
        alloc::raw::init(&mut self, make);
        // SAFETY: the complete owned extent now contains initialized elements.
        unsafe { self.assume_init() }
    }

    /// Initializes each element at its final address. On failure, drops the
    /// completed prefix and releases the backing and state.
    pub fn try_init<F>(
        self,
        mut make: impl FnMut(ptr::NonNull<T>) -> Result<T, F>,
    ) -> Result<Block<T, E, S>, F> {
        let base = self.pointer.cast::<T>();
        let values = (0..self.extent.len()).map(move |index| {
            // SAFETY: each index names a final position in the live backing.
            make(unsafe { base.add(index) })
        });
        // SAFETY: the range covers exactly the extent of this backing.
        unsafe { self.try_fill(values) }
    }

    /// Initializes every element without requiring its storage index.
    pub fn repeat_with(mut self, mut make: impl FnMut() -> T) -> Block<T, E, S> {
        self.fill_with(|| mem::MaybeUninit::new(make()));
        // SAFETY: the generator initialized the entire owned extent.
        unsafe { self.assume_init() }
    }
}

impl<T, E: alloc::raw::Extent, S> Block<T, E, S> {
    pub const fn empty(extent: alloc::raw::Empty<E>, state: S) -> Self {
        Self {
            extent: extent.into_inner(),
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
    /// Clones an exact slice in order through a fallible element factory.
    pub fn try_clone(
        source: &[T],
        make: impl FnMut(&T) -> Result<T, alloc::Exhausted>,
    ) -> Result<Self, alloc::Exhausted> {
        let block = array::Plan::from_slice(source).try_allocate(())?;
        // SAFETY: the retained slice supplies exactly the same element type,
        // count and order as the allocation planned from this source.
        unsafe { block.try_fill(source.iter().map(make)) }
    }

    /// Transfers the initialized allocation without copying its elements.
    pub fn into_vec(self) -> Vec<T> {
        let slice = into_slice(self);
        // SAFETY: this exact allocation's complete initialized length is also its capacity.
        unsafe { Vec::from_raw_parts(slice.cast(), slice.len(), slice.len()) }
    }
}

pub(in crate::alloc) fn boxed<T>(block: Block<T, usize, ()>) -> Box<[T]> {
    // SAFETY: the unit-state block transfers its entire initialized allocation,
    // including the aligned empty representation, to its matching Box layout.
    unsafe { Box::from_raw(into_slice(block)) }
}

fn into_slice<T>(block: Block<T, usize, ()>) -> *mut [T] {
    let block = mem::ManuallyDrop::new(block);
    ptr::slice_from_raw_parts_mut(block.pointer.as_ptr(), block.extent)
}

pub(super) fn layout<T, E: alloc::raw::Extent>(plan: &array::Plan<T, E>) -> Layout {
    // SAFETY: the typed plan retains the checked array layout for its immutable extent.
    unsafe { alloc::raw::Layout::<T>::layout(plan.extent().len()) }
}

pub(super) fn spare<T>(block: Block<mem::MaybeUninit<T>, usize>) -> Vec<T> {
    let slice = into_slice(block);
    // SAFETY: the whole typed allocation is spare capacity with zero published elements.
    unsafe { Vec::from_raw_parts(slice.cast(), 0, slice.len()) }
}

pub(super) fn empty(block: Block<mem::MaybeUninit<u8>, usize>) -> String {
    // SAFETY: the reserved vector publishes no bytes, which is valid UTF-8.
    unsafe { String::from_utf8_unchecked(spare(block)) }
}

pub(in crate::alloc) fn try_uninit<T>() -> Result<Box<mem::MaybeUninit<T>>, alloc::Exhausted> {
    let data = alloc::raw::LayoutExt::try_allocate(Layout::new::<T>())?;
    // SAFETY: the allocation has T's exact layout, including an aligned dangling pointer for a ZST.
    Ok(unsafe { Box::from_raw(data.as_ptr()) })
}

pub(in crate::alloc) fn try_fixed<T, const N: usize>()
-> Result<Box<[mem::MaybeUninit<T>; N]>, alloc::Exhausted> {
    let data = try_uninit::<[mem::MaybeUninit<T>; N]>()?;
    // SAFETY: every element of this fixed array may remain uninitialized.
    Ok(unsafe { data.assume_init() })
}

pub(in crate::alloc) fn try_repeat<T: Copy, const N: usize>(
    value: T,
) -> Result<Box<[T; N]>, alloc::Exhausted> {
    let mut data = try_fixed::<T, N>()?;
    data.fill(mem::MaybeUninit::new(value));
    // SAFETY: all N elements are initialized in the allocation with the same layout as [T; N].
    Ok(unsafe { Box::from_raw(Box::into_raw(data).cast::<[T; N]>()) })
}

pub(in crate::alloc) fn try_copy<T: Copy>(
    source: &[T],
) -> Result<Block<T, usize>, alloc::Exhausted> {
    let mut block = array::Plan::from_slice(source).try_allocate(())?;
    if mem::size_of_val(source) != 0 {
        block.write_copy_of_slice(source);
    }
    // SAFETY: the slice's plan supplied the exact extent and the copy initialized it in full.
    Ok(unsafe { block.assume_init() })
}

pub(in crate::alloc) fn try_string(source: &str) -> Result<String, alloc::Exhausted> {
    let bytes = try_copy(source.as_bytes())?.into_vec();
    // SAFETY: the complete allocation is an exact copy of this valid UTF-8 string.
    Ok(unsafe { String::from_utf8_unchecked(bytes) })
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
        let block = mem::ManuallyDrop::new(self);
        Block {
            extent: block.extent,
            // SAFETY: the consumed owner transfers its state once without running Drop.
            state: unsafe { ptr::read(&block.state) },
            pointer: block.pointer.cast(),
        }
    }
}

impl<T, E: alloc::raw::Extent, S> Block<mem::MaybeUninit<T>, E, S> {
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

    /// # Safety
    /// Every successful prefix fits this extent; completion fills it exactly.
    /// Failure drops the initialized prefix before releasing the source and backing.
    pub unsafe fn try_fill<F>(
        mut self,
        source: impl Iterator<Item = Result<T, F>>,
    ) -> Result<Block<T, E, S>, F> {
        let pointer = self.as_mut_ptr().cast::<T>();
        let mut filled = 0;
        for item in source {
            match item {
                Ok(value) => {
                    // SAFETY: this success admits one more element in the exact allocation.
                    unsafe { pointer.add(filled).write(value) };
                    filled += 1;
                }
                Err(error) => {
                    // SAFETY: only the first `filled` elements have been initialized.
                    unsafe { ptr::drop_in_place(ptr::slice_from_raw_parts_mut(pointer, filled)) };
                    return Err(error);
                }
            }
        }
        // SAFETY: terminal iteration completed exactly the retained extent.
        Ok(unsafe { self.assume_init() })
    }
}
