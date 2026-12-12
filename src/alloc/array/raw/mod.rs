use std::{alloc::Layout, marker, mem, ops, ptr, slice};

pub(in crate::alloc) use place::Place;
pub(in crate::alloc) use site::Site;

use crate::alloc::{self, array};

mod place;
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

    /// Initializes every element without requiring its storage index.
    pub fn repeat_with(self, mut make: impl FnMut() -> T) -> Block<T, E, S> {
        let mut fill = Fill::new(self);
        loop {
            fill = match fill.next() {
                ops::ControlFlow::Continue(vacant) => vacant.insert(make()),
                ops::ControlFlow::Break(block) => return block,
            };
        }
    }
}

/// Marks a writer whose next position is admitted.
#[derive(Debug)]
pub struct Vacant;

pub struct Filled<B>(marker::PhantomData<B>);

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

    fn settle(self, _: Filled<Self>) -> Block<T, E, S> {
        unsafe { self.assume_init() }
    }
}

/// Owns an unpublished backing and the initialized prefix written so far.
#[must_use = "dropping a writer releases its initialized prefix"]
pub struct Fill<B: Site, P = ()> {
    prefix: Prefix<B>,
    phase: marker::PhantomData<P>,
}

struct Prefix<B: Site> {
    site: B,
    len: usize,
}

impl<B: Site> Fill<B> {
    pub const fn new(site: B) -> Self {
        Self {
            prefix: Prefix { site, len: 0 },
            phase: marker::PhantomData,
        }
    }

    pub fn blank(self) -> B::Full
    where
        B::Item: alloc::Blank,
    {
        let mut fill = self;
        loop {
            fill = match fill.next() {
                ops::ControlFlow::Continue(vacant) => vacant.insert(alloc::Blank::BLANK),
                ops::ControlFlow::Break(full) => return full,
            };
        }
    }

    pub fn next(self) -> ops::ControlFlow<B::Full, Fill<B, Vacant>> {
        if self.prefix.len != self.prefix.site.extent() {
            return ops::ControlFlow::Continue(Fill {
                prefix: self.prefix,
                phase: marker::PhantomData,
            });
        }
        let prefix = mem::ManuallyDrop::new(self.prefix);
        // SAFETY: the consumed writer transfers its backing once; every position is initialized.
        let site = unsafe { ptr::read(&prefix.site) };
        ops::ControlFlow::Break(site.settle(Filled(marker::PhantomData)))
    }
}

impl<B: Site, P> Fill<B, P> {
    pub const fn site(&self) -> &B {
        &self.prefix.site
    }
}

impl<B: Site> Fill<B, Vacant> {
    pub const fn index(&self) -> usize {
        self.prefix.len
    }

    pub fn insert(mut self, value: B::Item) -> Fill<B> {
        // SAFETY: the admitted position is uninitialized and exclusively owned.
        unsafe { Place::write(self.prefix.site.place(), self.prefix.len, value) };
        self.prefix.len += 1;
        Fill {
            prefix: self.prefix,
            phase: marker::PhantomData,
        }
    }
}

impl<B: Site> Fill<B, Vacant> {
    pub fn as_mut_ptr(&mut self) -> B::Place {
        // SAFETY: the vacant phase admits this position inside the live backing.
        unsafe { Place::add(self.prefix.site.place(), self.prefix.len) }
    }

    /// # Safety
    /// The admitted position of every plane is initialized.
    pub unsafe fn assume(mut self) -> Fill<B> {
        self.prefix.len += 1;
        Fill {
            prefix: self.prefix,
            phase: marker::PhantomData,
        }
    }
}

impl<T, P> Fill<Block<mem::MaybeUninit<T>, usize>, P> {
    pub fn into_vec(self) -> Vec<T> {
        let prefix = mem::ManuallyDrop::new(self.prefix);
        let mut values = spare(unsafe { ptr::read(&prefix.site) });
        unsafe { values.set_len(prefix.len) };
        values
    }
}

impl<B: Site> Drop for Prefix<B> {
    fn drop(&mut self) {
        // SAFETY: exactly the first `len` positions are initialized.
        unsafe { Place::clear(self.site.place(), self.len) };
    }
}

const _: () = {
    type Plain = Block<mem::MaybeUninit<u8>, usize>;
    assert!(mem::size_of::<Filled<Plain>>() == 0);
    assert!(mem::size_of::<Fill<Plain>>() == 3 * mem::size_of::<usize>());
    assert!(mem::size_of::<Fill<Plain, Vacant>>() == 3 * mem::size_of::<usize>());
};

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

pub(super) fn layout<T, E: alloc::raw::Extent>(plan: &array::Plan<T, E>) -> Layout {
    // SAFETY: the typed plan retains the checked array layout for its immutable extent.
    unsafe { alloc::raw::Layout::<T>::layout(plan.extent().len()) }
}

pub(super) fn spare<T>(block: Block<mem::MaybeUninit<T>, usize>) -> Vec<T> {
    let slice = into_slice(block);
    // SAFETY: the whole typed allocation is spare capacity with zero published elements.
    unsafe { Vec::from_raw_parts(slice.cast(), 0, slice.len()) }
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
}
