use std::borrow::Borrow;

use crate::buffer::{
    self,
    pool::{owners, packed},
    write::consume::Error,
};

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

impl<'a> Measured<[&'a [u8]; 3]> {
    pub(in crate::buffer::pool) fn grouped<const P: usize, const S: usize>(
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

impl<'a> Measured<([u8; packed::LEN], [&'a [u8]; 4])> {
    pub(in crate::buffer::pool) fn try_record(
        slices @ [n1, n2, v1, v2]: [&'a [u8]; 4],
        flag: bool,
    ) -> Result<Self, packed::Error> {
        let name = packed::component(n1.len() + n2.len()).map_err(packed::Error::Name)?;
        let value = packed::component(v1.len() + v2.len()).map_err(packed::Error::Value)?;
        Ok(Self {
            input: (packed::header(name, value, flag), slices),
            len: packed::LEN + name as usize + value as usize,
        })
    }
}

impl<'a> Measured<(&'a [u8], usize, &'a [u8])> {
    pub(in crate::buffer::pool) fn repeated(
        record: &'a [u8],
        copies: usize,
        last: &'a [u8],
    ) -> Self {
        Self {
            input: (record, if record.is_empty() { 0 } else { copies }, last),
            len: record
                .len()
                .saturating_mul(copies)
                .saturating_add(last.len()),
        }
    }
}
