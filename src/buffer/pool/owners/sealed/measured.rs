use std::borrow::Borrow;

use crate::buffer::{self, pool, pool::owners, write::consume::Error};

#[must_use = "measured input must be consumed"]
pub struct Measured<I> {
    input: I,
    len: usize,
}

impl<I: buffer::raw::Transfer> buffer::raw::Transfer for Measured<I> {
    unsafe fn copy_to(&self, target: *mut u8) {
        unsafe { self.input.copy_to(target) };
    }
}

impl<I: buffer::raw::Transfer> owners::Known for Measured<I> {
    fn len(&self) -> usize {
        self.len
    }
}

impl<I> Measured<I> {
    pub(in crate::buffer) const fn len(&self) -> usize {
        self.len
    }

    pub(in crate::buffer) fn try_slices<'a, const N: usize>(
        input: I,
        capacity: usize,
    ) -> Result<Self, Error>
    where
        I: Borrow<[&'a [u8]; N]>,
    {
        let len = Error::checked_end(0, capacity, input.borrow())?;
        Ok(Self { input, len })
    }
}

impl<'a, const N: usize> Measured<[&'a [u8]; N]> {
    pub(in crate::buffer::pool) fn fragments<const WIDTH: usize, const CAPACITY: usize>(
        pool::Fragments {
            parts,
            shape: pool::EqualWidth(()),
        }: pool::Fragments<'a, N, WIDTH, CAPACITY>,
    ) -> Self {
        Self {
            input: parts.map(|part| part.as_slice()),
            len: CAPACITY,
        }
    }
}

impl<'a> Measured<[&'a [u8]; 3]> {
    pub(in crate::buffer::pool) fn framed<const P: usize, const S: usize>(
        prefix: &'a [u8; P],
        body: &'a [u8],
        suffix: &'a [u8; S],
    ) -> Self {
        const { assert!(S <= isize::MAX as usize && P <= isize::MAX as usize - S) };
        Self {
            input: [prefix, body, suffix],
            len: P + S + body.len(),
        }
    }
}

impl<'a, const P: usize, const N: usize> Measured<([u8; P], [&'a [u8]; N])> {
    pub(in crate::buffer) fn try_prefixed(input: ([u8; P], [&'a [u8]; N])) -> Result<Self, Error> {
        let len = Error::checked_end(P, usize::MAX, &input.1)?;
        Ok(Self { input, len })
    }
}
