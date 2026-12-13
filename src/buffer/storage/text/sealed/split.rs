use std::{ptr, str};

use crate::{alloc, base::marker::ThreadBound, buffer};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SplitError {
    Range {
        start: usize,
        end: usize,
        len: usize,
    },
    Head(str::Utf8Error),
    Tail(str::Utf8Error),
}

#[derive(Debug)]
pub struct Split<const N: usize> {
    bytes: Vec<u8>,
    cut: usize,
    _thread: ThreadBound,
}

impl<const N: usize> Split<N> {
    pub fn try_prepend(head: &str, tail: String) -> Result<Self, alloc::Error> {
        let cut = N.checked_add(head.len()).ok_or(alloc::Error::Overflow)?;
        let mut bytes = tail.into_bytes();
        let len = bytes.len();
        alloc::Global.try_grow(&mut bytes, cut)?;
        let target = bytes.as_mut_ptr();
        unsafe {
            ptr::copy(target, target.add(cut), len);
            target.write_bytes(0, N);
            buffer::raw::Transfer::copy_to(head.as_bytes(), target.add(N));
            bytes.set_len(cut + len);
        }
        Ok(Self {
            bytes,
            cut,
            _thread: ThreadBound::NEW,
        })
    }

    pub fn try_new(bytes: Vec<u8>, cut: usize) -> Result<Self, SplitError> {
        let head = bytes.get(N..cut).ok_or(SplitError::Range {
            start: N,
            end: cut,
            len: bytes.len(),
        })?;
        str::from_utf8(head).map_err(SplitError::Head)?;
        str::from_utf8(&bytes[cut..]).map_err(SplitError::Tail)?;
        Ok(Self {
            bytes,
            cut,
            _thread: ThreadBound::NEW,
        })
    }

    pub fn prefix_mut(&mut self) -> &mut [u8; N] {
        unsafe { &mut *self.bytes.as_mut_ptr().cast() }
    }

    pub fn as_slice(&self) -> &[u8] {
        &self.bytes
    }

    pub fn parts(&self) -> (&str, &str) {
        unsafe {
            let (before, tail) = self.bytes.split_at_unchecked(self.cut);
            (
                str::from_utf8_unchecked(before.get_unchecked(N..)),
                str::from_utf8_unchecked(tail),
            )
        }
    }
}
