use std::{mem::MaybeUninit, num::NonZero, slice::from_raw_parts_mut};

use crate::{
    base::{Zero, num::bounded},
    buffer::{
        self,
        bytes::bounded::{MAX, Value},
        pool::{self, state},
        resident, storage,
        storage::sealed,
        write::{self, edit},
    },
    mem::{Lease, Rejected, Return, credit, lease::Open},
};

/// # Safety
/// The nonnull initialized prefix stays immutable during shared access and satisfies all slice rules.
/// The visible start never exceeds the physical initialized prefix. Its allocation stays live for the loan.
pub(in crate::buffer) unsafe trait Prefix {
    fn prefix(&self) -> (*mut MaybeUninit<u8>, u32);

    fn start(&self) -> u32 {
        0
    }

    fn as_slice(&self) -> &[u8] {
        let (pointer, end) = self.prefix();
        let start = self.start();
        // SAFETY: the backend retains this exact initialized prefix for this borrow.
        unsafe { sealed::range(pointer.cast(), start as usize, (end - start) as usize) }
    }
}

/// # Safety
/// The initialized bytes fit the exclusive allocation, disjoint from its length word.
/// Pure projections preserve provenance, owner, length and capacity; writes and growth preserve these proofs.
pub(in crate::buffer) unsafe trait Exclusive {
    fn as_mut_ptr(&mut self) -> *mut MaybeUninit<u8>;

    fn len_mut(&mut self) -> &mut u32;

    fn capacity(&self) -> u32;

    fn remaining(&self) -> usize
    where
        Self: Prefix,
    {
        (self.capacity() - self.prefix().1) as usize
    }

    fn byte_ptr(&mut self) -> *mut u8 {
        self.as_mut_ptr().cast()
    }

    fn as_mut_slice(&mut self) -> &mut [u8] {
        let pointer = self.byte_ptr();
        let len = self.len_mut();
        // SAFETY: this exclusive owner retains its exact initialized prefix.
        unsafe { sealed::range_mut(pointer, 0, *len as usize) }
    }

    fn spare_parts(&mut self) -> Parts<'_> {
        split(self).1
    }

    unsafe fn edit<const N: usize>(&mut self, offset: usize) -> edit::Edit<'_, N> {
        let (pointer, spare) = split(self);
        let prefix = unsafe { &mut *pointer.add(offset).cast::<[u8; N]>() };
        edit::Edit::new(prefix, write::raw::spare(spare))
    }

    fn fill(&mut self, byte: u8) {
        let (len, spare) = self.spare_parts();
        let end = *len + spare.len() as u32;
        // SAFETY: each byte is exclusively borrowed and writes initialize the whole suffix.
        unsafe { spare.as_mut_ptr().write_bytes(byte, spare.len()) };
        *len = end;
    }
}

type Parts<'a> = (&'a mut u32, &'a mut [MaybeUninit<u8>]);

fn split<T: Exclusive + ?Sized>(owner: &mut T) -> (*mut MaybeUninit<u8>, Parts<'_>) {
    let capacity = owner.capacity();
    let pointer = owner.as_mut_ptr();
    let len = owner.len_mut();
    let used = *len as usize;
    // SAFETY: the backend pairs this length word with its disjoint live
    // allocation, whose remaining suffix is exclusive and unpublished.
    let spare = unsafe { from_raw_parts_mut(pointer.add(used), capacity as usize - used) };
    (pointer, (len, spare))
}

/// # Safety
/// Moving the owner preserves the exclusive allocation and its capacity.
unsafe trait Stable: Exclusive + AsRef<[u8]> {}

// SAFETY: moving the owned allocation preserves its backing and capacity.
unsafe impl<P: buffer::raw::Policy> Stable for storage::Owned<P> {}

// SAFETY: Span retains stable slot storage; Exclusive excludes live prefix aliases.
unsafe impl<K: buffer::raw::Backing, S: state::State> Stable for pool::Span<K, pool::Owned, S> where
    Self: Exclusive
{
}

// SAFETY: the stable backing and exclusive prefix remain paired through native completion.
unsafe impl<T: Stable> buffer::raw::Target for T {
    fn capacity(&self) -> usize {
        Exclusive::capacity(self) as usize
    }

    fn truncate(&mut self, len: usize) {
        buffer::raw::Length::truncate(self.len_mut(), len);
    }

    unsafe fn spare(&mut self) -> &mut [MaybeUninit<u8>] {
        self.spare_parts().1
    }

    unsafe fn complete(&mut self, amount: usize) {
        *self.len_mut() += amount as u32;
    }

    unsafe fn set_len(&mut self, len: usize) {
        *self.len_mut() = len as u32;
    }
}

pub struct Output<R: Return> {
    lease: Lease<R, Open>,
    start: u32,
}

impl<R: Return<Item: buffer::raw::Target>> Output<R> {
    pub fn try_new(
        lease: Lease<R, Open>,
    ) -> Result<Self, Rejected<Lease<R, Open>, buffer::raw::SizeError>> {
        let Some(size) = NonZero::new(buffer::raw::Target::capacity(lease.item())) else {
            return Err(Rejected::new(lease, buffer::raw::SizeError::Empty));
        };
        if let Err(error) = bounded::raw::NonZeroU32::<1, { MAX as u32 }>::try_usize(size) {
            return Err(Rejected::new(
                lease,
                buffer::raw::SizeError::Overflow(error),
            ));
        }
        Ok(Self { lease, start: 0 })
    }

    pub fn try_append(&mut self) -> Result<(), Zero> {
        let item = self.lease.item();
        let start = item.as_ref().len();
        if start == buffer::raw::Target::capacity(item) {
            return Err(Zero);
        }
        self.start = start as u32;
        Ok(())
    }

    pub fn truncate(&mut self) {
        buffer::raw::Target::truncate(self.lease.item_mut(), self.start as usize);
    }

    pub fn reset(&mut self) {
        self.start = 0;
        self.truncate();
    }

    pub fn initialized(&self) -> Value<&[u8]> {
        Value(self.lease.item().as_ref())
    }

    pub fn suffix(&mut self) -> Value<&mut write::Output> {
        Value(write::Output::from_mut(unsafe {
            buffer::raw::Target::spare(self.lease.item_mut())
        }))
    }

    /// # Safety
    /// Consume the matching terminal receipt for this unchanged suffix initialized through `amount`.
    pub unsafe fn complete(&mut self, amount: NonZero<usize>) {
        unsafe { buffer::raw::Target::complete(self.lease.item_mut(), amount.get()) };
    }

    pub fn into_lease(self) -> Lease<R, Open> {
        self.lease
    }
}

impl<'d, R: Return<Item = storage::Owned<resident::Budget<'d>>>> Output<R> {
    pub fn try_allocate(
        sink: R,
        budget: resident::Budget<'d>,
        size: bounded::raw::NonZeroU32<1, { MAX as u32 }>,
    ) -> Result<Self, storage::AllocError<credit::Error>> {
        let item = storage::Owned::try_admitted(budget, Some(size.nonzero()))?;
        Ok(Self {
            lease: Lease::open(sink, item),
            start: 0,
        })
    }
}
