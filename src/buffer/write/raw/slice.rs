use std::{
    borrow::{Borrow, BorrowMut},
    marker,
    mem::MaybeUninit,
    ptr, slice,
};

use crate::buffer::{
    self,
    pool::{Span, owners::Plain},
    storage,
    storage::sealed::{range, range_mut},
    write,
    write::{consume, edit, sealed::output},
};

/// A checked writer exposing only its initialized prefix.
pub struct Slice<'a, L = usize, N = usize> {
    base: ptr::NonNull<u8>,
    pub(in crate::buffer::write::raw) len: L,
    capacity: usize,
    borrow: marker::PhantomData<(&'a mut [MaybeUninit<u8>], N)>,
}

impl<'a> Slice<'a> {
    pub fn new(out: &'a mut [u8]) -> Self {
        let capacity = out.len();
        new_parts(ptr::NonNull::from(out).cast(), 0, capacity)
    }

    pub fn uninit(out: &'a mut [MaybeUninit<u8>]) -> Self {
        Self::output(write::Output::from_mut(out))
    }

    pub fn output(out: &'a mut write::Output) -> Self {
        let capacity = out.len();
        new_parts(ptr::NonNull::from(out).cast(), 0, capacity)
    }
}

pub(super) fn new_parts<'a, L, N>(
    base: ptr::NonNull<u8>,
    len: L,
    capacity: usize,
) -> Slice<'a, L, N> {
    Slice {
        base,
        len,
        capacity,
        borrow: marker::PhantomData,
    }
}

const _: () = {
    assert!(size_of::<Slice<'static>>() == 3 * size_of::<usize>());
    assert!(size_of::<Option<Slice<'static>>>() == size_of::<Slice<'static>>());
    assert!(size_of::<Slice<'static, &'static mut usize>>() == 3 * size_of::<usize>());
};

unsafe impl<L: BorrowMut<N>, N: buffer::raw::Length> Writer for Slice<'_, L, N> {
    type Len = N;

    fn parts(&mut self) -> (&mut N, &mut [MaybeUninit<u8>]) {
        let len = self.len.borrow_mut();
        let used = N::into_usize(*len);
        let out = unsafe {
            slice::from_raw_parts_mut(self.base.as_ptr().add(used).cast(), self.capacity - used)
        };
        (len, out)
    }
}

/// # Safety
/// The count and disjoint spare belong to one exclusive owner. Their sum fits Len.
pub(in crate::buffer) unsafe trait Writer {
    type Len: buffer::raw::Length;

    fn parts(&mut self) -> (&mut Self::Len, &mut [MaybeUninit<u8>]);
}

impl<'a> From<(&'a mut write::Staged<'_, usize>, usize)> for Slice<'a, &'a mut usize> {
    fn from((stage, limit): (&'a mut write::Staged<'_, usize>, usize)) -> Self {
        let end = stage.len + (stage.capacity - stage.len).min(limit);
        let base = ptr::NonNull::from(stage.out.spare_capacity_mut()).cast();
        new_parts(base, &mut stage.len, end)
    }
}

impl<'a, N: buffer::raw::Length> Slice<'a, &'a mut N, N> {
    /// # Safety
    /// `len <= out.len() <= N::MAX`; the first `len` bytes are initialized.
    pub unsafe fn from_parts(out: &'a mut [MaybeUninit<u8>], len: &'a mut N) -> Self {
        let capacity = out.len();
        new_parts(ptr::NonNull::from(out).cast(), len, capacity)
    }
}

impl<'a, L: BorrowMut<N>, N: buffer::raw::Length> Slice<'a, L, N> {
    pub fn len(&self) -> usize {
        N::into_usize(*self.len.borrow())
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn remaining(&self) -> usize {
        self.capacity - self.len()
    }

    pub fn try_limit(mut self, required: usize, tail: usize) -> Result<Self, consume::Error> {
        let used = self.len();
        let room = (self.capacity - used).saturating_sub(tail);
        consume::Error::check(required, room)?;
        self.capacity = used + required;
        Ok(self)
    }

    /// # Safety
    /// Preserve previously initialized backing and advance the count only over initialized bytes within the returned suffix.
    pub unsafe fn spare_parts(&mut self) -> (&mut N, &mut [MaybeUninit<u8>]) {
        self.parts()
    }

    /// Overwrites the remaining capacity without advancing the count.
    pub fn wipe_spare(mut self) {
        for byte in self.parts().1 {
            // SAFETY: this exclusive spare slot is writable and outside the prefix.
            unsafe { output::zero(byte.as_mut_ptr().cast::<[u8; 1]>()) };
        }
    }

    /// Lends this writer's actual progress without lending its identity.
    pub fn reborrow(&mut self) -> Slice<'_, &mut N, N> {
        new_parts(self.base, self.len.borrow_mut(), self.capacity)
    }

    pub fn stage(&mut self) -> write::raw::Stage<'_, 'a, L, N> {
        let room = self.remaining();
        write::raw::Stage {
            parent: self,
            len: 0,
            room,
        }
    }

    pub fn try_stage(
        &mut self,
        room: usize,
    ) -> Result<write::raw::Stage<'_, 'a, L, N>, consume::Error> {
        let stage = self.stage();
        consume::Error::check(room, stage.room)?;
        Ok(write::raw::Stage { room, ..stage })
    }

    /// Returns exactly the written prefix under the original exclusive borrow.
    pub fn into_mut(self) -> &'a mut [u8] {
        // SAFETY: only successful writes extend this exact initialized prefix;
        // a lent count retains its parent's exclusive borrow for the returned slice.
        unsafe { range_mut(self.base.as_ptr(), 0, self.len()) }
    }

    /// Succeeds only after the complete original output slice was written.
    pub fn try_complete(self) -> Result<(), consume::Error> {
        consume::Error::check(self.capacity, self.len())
    }

    pub fn try_fill(&mut self, source: impl buffer::raw::Initializer) -> Option<usize> {
        let (count, suffix) = self.parts();
        let added = source.len();
        if added != suffix.len() {
            return None;
        }
        // SAFETY: the stable initializer length equals the exclusive suffix.
        unsafe { source.initialize(write::Output::from_mut(suffix)) };
        let end = N::into_usize(*count) + added;
        *count = N::from_usize(end);
        Some(end)
    }
}

impl<L: BorrowMut<N>, N: buffer::raw::Length> AsRef<[u8]> for Slice<'_, L, N> {
    fn as_ref(&self) -> &[u8] {
        // SAFETY: the original exclusive loan retains this initialized prefix.
        unsafe { range(self.base.as_ptr(), 0, self.len()) }
    }
}

// SAFETY: the editable header is disjoint from the nested writer's spare.
unsafe impl<const N: usize> Writer for edit::Edit<'_, N> {
    type Len = u32;

    fn parts(&mut self) -> (&mut u32, &mut [MaybeUninit<u8>]) {
        self.spare.parts()
    }
}

trait Direct: buffer::raw::Exclusive {}

impl<P: buffer::raw::Policy> Direct for storage::Owned<P> {}
impl<L, M> Direct for Span<Plain<L>, M> where Plain<L>: buffer::raw::Backing {}
impl<const N: usize, T, C: Borrow<u32>> Direct for super::Spare<'_, N, T, C> {}

unsafe impl<W: Direct> Writer for W {
    type Len = u32;

    fn parts(&mut self) -> (&mut u32, &mut [MaybeUninit<u8>]) {
        self.spare_parts()
    }
}

// SAFETY: the vector is exclusively reserved, with unpublished writes counted in L.
unsafe impl<L: buffer::raw::Length> Writer for write::Staged<'_, L> {
    type Len = L;

    fn parts(&mut self) -> (&mut L, &mut [MaybeUninit<u8>]) {
        let used = self.len.into_usize();
        let limit = self.capacity.into_usize();
        // SAFETY: staged progress never exceeds the admitted suffix of this vector.
        let spare = unsafe { self.out.spare_capacity_mut().get_unchecked_mut(used..limit) };
        (&mut self.len, spare)
    }
}

// SAFETY: the retained vector cannot grow or publish during this stage. Its
// admitted suffix is exclusive, isize-bounded and disjoint from the staged count.
unsafe impl buffer::raw::Exclusive for write::Staged<'_, u32> {
    fn as_mut_ptr(&mut self) -> *mut MaybeUninit<u8> {
        self.out.spare_capacity_mut().as_mut_ptr()
    }

    fn len_mut(&mut self) -> &mut u32 {
        &mut self.len
    }

    fn capacity(&self) -> u32 {
        self.capacity
    }
}
