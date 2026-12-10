use std::{convert::Infallible, marker::PhantomData, mem::MaybeUninit, slice};

use crate::buffer::{
    self,
    pool::{Limit, Span, owners},
    write,
};

pub struct Cursor<'a>(pub(super) *mut u8, PhantomData<&'a mut [MaybeUninit<u8>]>);

impl<'a> Cursor<'a> {
    /// # Safety
    /// All writes through this cursor must fit the exclusive target.
    pub unsafe fn new(target: &'a mut [MaybeUninit<u8>]) -> Self {
        Self(target.as_mut_ptr().cast(), PhantomData)
    }

    /// # Safety
    /// The unchanged initializer has exactly the limit's remaining extent.
    pub unsafe fn initialize<L, M, B>(
        bound: Limit<Span<owners::Plain<L>, M>, B>,
        source: impl buffer::raw::Initializer,
    ) -> (Span<owners::Plain<L>, M>, B)
    where
        owners::Plain<L>: buffer::raw::Backing,
    {
        use buffer::raw::Exclusive as _;
        let len = bound.remaining();
        let (mut target, brand) = bound.into_parts();
        let start = target.len();
        let base = target.as_mut_ptr();
        // SAFETY: this same exclusive slot admits the initializer's exact extent.
        let out = unsafe { slice::from_raw_parts_mut(base.add(start), len) };
        // SAFETY: the initializer owns the admitted suffix until it is fully initialized.
        unsafe { source.initialize(out) };
        *target.len_mut() = (start + len) as u32;
        (target, brand)
    }
}

impl write::Sink for Cursor<'_> {
    type Error = Infallible;

    fn write_slice(&mut self, bytes: &[u8]) -> Result<(), Self::Error> {
        use buffer::raw::Transfer as _;

        // SAFETY: each fragment fits the admitted suffix under the cursor's contract.
        unsafe {
            bytes.copy_to(self.0);
            self.0 = self.0.add(bytes.len());
        }
        Ok(())
    }

    fn write_slices<const N: usize>(&mut self, slices: [&[u8]; N]) -> Result<(), Self::Error> {
        for slice in slices {
            self.write_slice(slice)?;
        }
        Ok(())
    }
}
