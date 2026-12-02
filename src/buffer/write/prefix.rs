use std::{mem::MaybeUninit, num::NonZero, slice};

use crate::buffer::{self, storage, write, write::consume};

/// An admitted fixed header followed by one unpublished body.
pub struct Prefix<O, const HEAD: usize> {
    owner: O,
    len: u32,
}

impl<'a, const HEAD: usize> Prefix<&'a mut [MaybeUninit<u8>], HEAD> {
    pub fn try_new(out: &'a mut [MaybeUninit<u8>], body: u32) -> Result<Self, consume::Error> {
        const { assert!(HEAD != 0 && HEAD <= u32::MAX as usize) };
        let required = (body as usize).saturating_add(HEAD);
        consume::Error::check(required, out.len())?;
        // SAFETY: admission retains the complete header and body in this exact loan.
        let owner = unsafe { out.get_unchecked_mut(..required) };
        Ok(Self { owner, len: 0 })
    }

    pub fn body(&mut self) -> write::raw::Slice<'_, &mut u32, u32> {
        // SAFETY: this admitted fixed header precedes the unchanged body suffix.
        unsafe {
            write::raw::Slice::from_parts(self.owner.get_unchecked_mut(HEAD..), &mut self.len)
        }
    }

    pub fn prepend(self, header: [u8; HEAD]) -> storage::NonEmpty<&'a [u8]> {
        let written = prepend(self.owner.as_mut_ptr(), &header, self.len);
        // SAFETY: the fixed nonempty header and written body share this original loan.
        let bytes = unsafe { slice::from_raw_parts(self.owner.as_ptr().cast(), written) };
        unsafe { storage::NonEmpty::assume(bytes) }
    }
}

impl<const HEAD: usize> Prefix<storage::Owned, HEAD> {
    pub fn try_with(body: u32) -> Result<Self, storage::AllocError> {
        const { assert!(HEAD != 0 && HEAD <= u32::MAX as usize) };
        consume::Error::check(body as usize, u32::MAX as usize - HEAD).map_err(|error| {
            let (required, _) = error.into_parts();
            storage::AllocError::Capacity(consume::Error::new(
                required.saturating_add(HEAD),
                u32::MAX as usize,
            ))
        })?;
        let capacity = NonZero::<u32>::MIN.saturating_add(body + HEAD as u32 - 1);
        let owner = storage::Owned::try_nonzero(capacity)?;
        Ok(Self { owner, len: 0 })
    }

    pub fn body(&mut self) -> write::raw::Slice<'_, &mut u32, u32> {
        // SAFETY: this fresh allocation retains the exact header and original body count.
        unsafe {
            let body = slice::from_raw_parts_mut(
                self.owner.as_mut_ptr().add(HEAD).cast(),
                self.owner.capacity() - HEAD,
            );
            write::raw::Slice::from_parts(body, &mut self.len)
        }
    }

    pub fn prepend(mut self, header: [u8; HEAD]) -> storage::NonEmpty<storage::Owned> {
        let written = prepend(self.owner.as_mut_ptr().cast(), &header, self.len);
        // SAFETY: this original owner's fixed header and body are now fully initialized.
        unsafe {
            buffer::raw::Target::set_len(&mut self.owner, written);
            storage::NonEmpty::assume(self.owner)
        }
    }
}

fn prepend<const N: usize>(target: *mut MaybeUninit<u8>, header: &[u8; N], len: u32) -> usize {
    // SAFETY: both private callers retain this exact admitted header and initialized body.
    unsafe {
        target
            .cast::<u8>()
            .copy_from_nonoverlapping(header.as_ptr(), N)
    };
    N + len as usize
}

const _: () = {
    assert!(size_of::<Prefix<&mut [MaybeUninit<u8>], 5>>() == 3 * size_of::<usize>());
    assert!(
        size_of::<Prefix<storage::Owned, 5>>() == size_of::<storage::Owned>() + size_of::<usize>()
    );
};
