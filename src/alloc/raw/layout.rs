use std::{alloc, marker, mem, num::NonZero, ptr};

use crate::alloc::{Exhausted, array, sealed, tail::Plan};

struct Sealed<F>(F);

const fn padded<H, T, N: crate::alloc::raw::TailExtent>(len: Sealed<usize>) -> alloc::Layout {
    Layout::<T>::tail(Sealed((Plan::<H, T, N>::PREFIX, len.0)))
        .0
        .pad_to_align()
}

pub struct Layout<T>(marker::PhantomData<fn() -> T>);

impl<T> Layout<T> {
    pub(crate) const ROOT: Self = Self(marker::PhantomData);

    /// Global allocation operations for one exact standard layout.
    pub fn try_allocate(layout: alloc::Layout) -> Result<ptr::NonNull<T>, Exhausted> {
        if layout.size() == 0 {
            return Ok(layout.dangling_ptr().cast());
        }
        unsafe { sealed::try_new(layout, false) }
    }

    /// # Safety
    pub unsafe fn deallocate(layout: alloc::Layout, pointer: ptr::NonNull<T>) {
        if layout.size() != 0 {
            unsafe { sealed::dealloc(layout, pointer) };
        }
    }

    /// Largest unpadded byte extent accepted at this element alignment.
    pub(crate) const MAX: u128 = isize::MAX as u128 - (mem::align_of::<T>() as u128 - 1);

    pub(crate) const fn try_layout(len: usize) -> Result<alloc::Layout, crate::alloc::Overflow> {
        match alloc::Layout::array::<T>(len) {
            Ok(layout) => Ok(layout),
            Err(_) => Err(crate::alloc::Overflow),
        }
    }

    pub(crate) const fn try_extend(
        prior: alloc::Layout,
        len: usize,
    ) -> Result<(alloc::Layout, usize), crate::alloc::Overflow> {
        let tail = match Self::try_layout(len) {
            Ok(layout) => layout,
            Err(error) => return Err(error),
        };
        match prior.extend(tail) {
            Ok(layout) => Ok(layout),
            Err(_) => Err(crate::alloc::Overflow),
        }
    }

    pub(in crate::alloc) fn array<E: crate::alloc::raw::Extent>(
        plan: &array::Plan<T, E>,
    ) -> alloc::Layout {
        Self::root(Sealed(plan.extent().len()))
    }

    const fn root(Sealed(len): Sealed<usize>) -> alloc::Layout {
        let align = NonZero::<usize>::MIN.saturating_add(mem::align_of::<T>() - 1);
        Self::end(Sealed((0, len, align)))
    }

    pub(crate) const fn offset(size: usize) -> usize {
        let mask = mem::align_of::<T>() - 1;
        size.wrapping_add(mask) & !mask
    }

    /// # Safety
    /// Extending `prior` by this exact array forms a representable layout.
    pub(crate) const unsafe fn extend(prior: alloc::Layout, len: usize) -> (alloc::Layout, usize) {
        Self::tail(Sealed((prior, len)))
    }

    pub(in crate::alloc) fn headed<H, N: crate::alloc::raw::TailExtent>(
        plan: Plan<H, T, N>,
    ) -> alloc::Layout {
        padded::<H, T, N>(Sealed(plan.extent().len()))
    }

    pub(in crate::alloc) const fn size<H>(plan: Plan<H, T>) -> usize {
        padded::<H, T, usize>(Sealed(plan.extent())).size()
    }

    const fn tail(Sealed((prior, len)): Sealed<(alloc::Layout, usize)>) -> (alloc::Layout, usize) {
        let offset = Self::offset(prior.size());
        let align = NonZero::<usize>::MIN.saturating_add(prior.align() - 1);
        (Self::end(Sealed((offset, len, align))), offset)
    }

    /// # Safety
    /// `offset` is aligned for `T`; the array starting there fits a layout at the larger of `align` and `T`'s alignment.
    /// `align` is a power of two; that complete extent bounds the product and sum.
    pub(crate) const unsafe fn at(
        offset: usize,
        len: usize,
        align: NonZero<usize>,
    ) -> alloc::Layout {
        Self::end(Sealed((offset, len, align)))
    }

    pub(in crate::alloc) fn shape<S: crate::alloc::raw::Shape<Last = T> + ?Sized>(
        shape: &S,
    ) -> alloc::Layout {
        let align = mem::align_of::<S::Root>()
            .max(mem::align_of::<S::Tail>())
            .max(mem::align_of::<S::Extra>());
        let align = NonZero::<usize>::MIN.saturating_add(align - 1);
        Self::end(Sealed((shape.last(), shape.len(), align))).pad_to_align()
    }

    const fn end(
        Sealed((offset, len, align)): Sealed<(usize, usize, NonZero<usize>)>,
    ) -> alloc::Layout {
        let size = offset + mem::size_of::<T>() * len;
        let element = mem::align_of::<T>();
        let align = if align.get() > element {
            align.get()
        } else {
            element
        };
        unsafe { alloc::Layout::from_size_align_unchecked(size, align) }
    }

    pub(in crate::alloc) fn try_grow<const GEOMETRIC: bool>(
        values: &mut Vec<T>,
        extra: usize,
    ) -> Result<(), crate::alloc::Error> {
        let needed = values
            .len()
            .checked_add(extra)
            .ok_or(crate::alloc::Error::Overflow)?;
        if needed <= values.capacity() {
            return Ok(());
        }
        let capacity = if GEOMETRIC {
            Self::reserve(values.capacity(), needed)
        } else {
            needed
        };
        let target = Self::try_layout(capacity)?;
        let source = Self::root(Sealed(values.capacity()));
        // SAFETY: Vec supplies a non-null allocation pointer, including empty
        // capacity, without creating a slice borrow limited to initialized entries.
        let pointer = unsafe { ptr::NonNull::new_unchecked(values.as_mut_ptr().cast::<u8>()) };
        // SAFETY: needed exceeds Vec capacity; the zero-sized source uses the
        // checked allocator entry point, while nonzero growth retains alignment
        // and ownership of the source.
        let pointer = unsafe {
            if source.size() == 0 {
                sealed::try_new(target, false)
            } else {
                sealed::resize(source, pointer, target)
            }
        }?;
        let len = values.len();
        // SAFETY: successful growth consumed the old allocation. Replace its stale
        // representation without dropping the retained initialized elements.
        unsafe {
            ptr::write(
                values,
                Vec::from_raw_parts(pointer.cast::<T>().as_ptr(), len, capacity),
            )
        };
        Ok(())
    }

    pub fn reserve(capacity: usize, required: usize) -> usize {
        if required <= capacity {
            return capacity;
        }
        let minimum = match mem::size_of::<T>() {
            1 => 8,
            0..=1024 => 4,
            _ => 1,
        };
        required.max(capacity.saturating_mul(2)).max(minimum)
    }
}

impl<T> crate::alloc::raw::Recipe for Layout<T> {
    type Fields = Self;

    fn try_build(self) -> Result<crate::alloc::raw::Bundle<Self::Fields>, crate::alloc::Overflow> {
        Ok(crate::alloc::raw::Bundle::root())
    }

    unsafe fn build(self) -> crate::alloc::raw::Bundle<Self::Fields> {
        crate::alloc::raw::Bundle::root()
    }
}
