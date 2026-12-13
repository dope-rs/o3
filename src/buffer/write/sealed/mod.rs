use std::mem::MaybeUninit;

use crate::buffer::{
    self,
    storage::sealed::range_mut,
    write::{self, consume},
};

pub(super) mod block;
mod commit;
pub(super) mod digits;
mod init;
pub(super) mod output;
mod sink;
mod spareext;
pub(super) mod vectors;

struct Filled<'a>(&'a mut Vec<u8>, usize);

impl<'a> Filled<'a> {
    fn publish(self) -> &'a mut [u8] {
        let Self(out, len) = self;
        let start = out.len();
        // SAFETY: the caller retained this initialized suffix within capacity.
        unsafe { out.set_len(start + len) };
        // SAFETY: publication cannot reallocate; this initialized suffix retains out's
        // exclusive borrow. An empty suffix uses the valid end or dangling empty pointer.
        unsafe { range_mut(out.as_mut_ptr(), start, len) }
    }
}

pub(super) fn try_prefix<'a, const N: usize>(
    mut spare: write::raw::Spare<'a>,
    prefix: &[u8; N],
) -> Result<(&'a mut [u8; N], write::raw::Spare<'a>), consume::Error> {
    let start = spare.len();
    write::Sink::write_slice(&mut spare, prefix)?;
    // SAFETY: this new array is initialized; the retained spare appends only after it.
    let prefix = unsafe { &mut *spare.pointer.as_ptr().add(start).cast::<[u8; N]>() };
    Ok((prefix, spare))
}

/// # Safety
/// The original count and exclusive suffix together fit L's domain.
pub(super) unsafe fn try_append<L: buffer::raw::Length, const N: usize>(
    (len, out): (&mut L, &mut [MaybeUninit<u8>]),
    slices: [&[u8]; N],
) -> Result<(), consume::Error> {
    let added = consume::Error::checked_end(0, out.len(), &slices)?;
    // SAFETY: admission checked every stable fragment before the first copy.
    unsafe { copy((len, out), &slices, added) };
    Ok(())
}

/// # Safety
/// The source's complete byte count fits the original disjoint suffix and L.
unsafe fn copy<L: buffer::raw::Length, T: buffer::raw::Transfer + ?Sized>(
    (len, out): (&mut L, &mut [MaybeUninit<u8>]),
    source: &T,
    added: usize,
) {
    let end = len.into_usize() + added;
    // SAFETY: the caller admitted the complete source in this original destination.
    unsafe { write::raw::publish((len, out.as_mut_ptr().cast()), source, end) };
}
