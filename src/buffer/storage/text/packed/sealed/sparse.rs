use std::{num::NonZero, ptr, str};

use crate::buffer::storage::text::sealed::short;
use crate::{
    alloc,
    buffer::{self, bytes::bounded::Text, resident, storage, write},
    mem::rc,
};

pub struct Records<S, const N: usize, H = ()> {
    pub(in crate::buffer::storage::text) source: S,
    pub(in crate::buffer::storage::text) extra: H,
    keys: [Option<NonZero<u32>>; N],
}

pub struct Scan<'a, const N: usize, H = ()> {
    len: usize,
    pub(in crate::buffer::storage::text) rest: &'a [u8],
    pub(in crate::buffer::storage::text) extra: &'a mut H,
    keys: &'a mut [Option<NonZero<u32>>; N],
}

pub struct Sparse<const N: usize>(Records<storage::Owned, N>);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShortError {
    Read {
        offset: usize,
        requested: usize,
        remaining: usize,
    },
    Utf8(str::Utf8Error),
    Nul(usize),
    Offset(usize),
}

impl<S: buffer::raw::Source, const N: usize, H> Records<S, N, H> {
    pub fn new(source: S) -> Self
    where
        H: Default,
    {
        Self {
            source,
            extra: H::default(),
            keys: [None; N],
        }
    }

    pub fn scan(&mut self) -> Scan<'_, N, H> {
        let input = self.source.as_ref();
        Scan {
            len: input.len(),
            rest: input,
            keys: &mut self.keys,
            extra: &mut self.extra,
        }
    }

    pub fn as_slice(&self) -> &[u8] {
        self.source.as_ref()
    }

    pub fn contains(&self, index: usize) -> bool {
        self.keys.get(index).is_some_and(Option::is_some)
    }

    pub fn get(&self, index: usize) -> Option<&str> {
        let start = self.keys.get(index).copied().flatten()?.get() as usize;
        let bytes = self.as_slice();
        unsafe {
            let len = usize::from(*bytes.get_unchecked(start - 1));
            Some(str::from_utf8_unchecked(
                bytes.get_unchecked(start..start + len),
            ))
        }
    }
}

impl<S, const N: usize, H> Records<S, N, Option<H>> {
    pub const fn extra(&self) -> Option<&H> {
        self.extra.as_ref()
    }
}

impl<const N: usize, H: Copy> Records<storage::Shared, N, H> {
    pub fn try_clone(&self) -> Result<Self, rc::Error> {
        Ok(Self {
            source: self.source.try_clone()?,
            keys: self.keys,
            extra: self.extra,
        })
    }
}

impl<const N: usize, H> Records<&[u8], N, H> {
    pub fn try_copy<'d>(
        self,
        budget: resident::Budget<'d>,
    ) -> Result<Records<storage::Shared<resident::State<'d>>, N, H>, resident::AllocError> {
        let source = resident::Exact::try_slices(budget, [self.source])?;
        Ok(Records {
            source: source.into_shared(),
            keys: self.keys,
            extra: self.extra,
        })
    }
}

impl<'a, const N: usize, H> Scan<'a, N, H> {
    pub const fn offset(&self) -> usize {
        self.len - self.rest.len()
    }

    pub const fn remaining(&self) -> usize {
        self.rest.len()
    }

    pub fn take<const M: usize>(&mut self) -> Option<&'a [u8; M]> {
        let (head, rest) = self.rest.split_first_chunk()?;
        self.rest = rest;
        Some(head)
    }

    pub fn try_short<const I: usize>(&mut self) -> Result<&'a str, ShortError> {
        const { assert!(I < N) }
        let offset = self.offset();
        let (value, rest) = short(self.rest, offset)?;
        let start = offset + 1;
        let Ok(key) = u32::try_from(start) else {
            return Err(ShortError::Offset(start));
        };
        self.keys[I] = NonZero::new(key);
        self.rest = rest;
        Ok(value)
    }
}

impl<const N: usize> Default for Sparse<N> {
    fn default() -> Self {
        Self(Records::new(storage::Owned::default()))
    }
}

impl<const N: usize> Sparse<N> {
    pub fn try_set<const I: usize, const CAP: usize>(
        &mut self,
        value: Text<'_, 255>,
    ) -> Result<(), alloc::Exhausted> {
        const { assert!(I < N && N <= u32::MAX as usize / 256 && CAP <= u32::MAX as usize) }
        let value = value.as_str().as_bytes();
        let (bytes, keys) = (&mut self.0.source, &mut self.0.keys);
        let used = bytes.len();
        let (tag, after) = if let Some(key) = keys[I] {
            let start = key.get() as usize;
            let field = unsafe { bytes.as_mut_ptr().add(start) };
            let len = usize::from(unsafe { *field.sub(1) });
            if len == value.len() {
                unsafe { buffer::raw::Transfer::copy_to(value, field) };
                return Ok(());
            }
            (start - 1, start + len)
        } else {
            (used, used)
        };
        let removed = after - tag;
        let retained = used - removed;
        let need = retained + value.len() + 1;
        let capacity = bytes.capacity();
        if need > capacity {
            let total = need.max(capacity.saturating_mul(2).min(CAP));
            bytes.try_reserve(unsafe { NonZero::new_unchecked(total as u32) })?;
        }
        let target = bytes.as_mut_ptr();
        if after < used {
            unsafe { ptr::copy(target.add(after), target.add(tag), used - after) };
            for key in keys.iter_mut() {
                if let Some(offset) = *key
                    && offset.get() as usize > after
                {
                    *key = NonZero::new(offset.get() - removed as u32);
                }
            }
        }
        let source = ([value.len() as u8], [value]);
        unsafe { write::raw::publish((&mut bytes.len, target.add(retained)), &source, need) };
        keys[I] = NonZero::new(retained as u32 + 1);
        Ok(())
    }

    pub fn freeze<H>(self, extra: Option<H>) -> Records<storage::Shared, N, Option<H>> {
        Records {
            source: self.0.source.freeze(),
            keys: self.0.keys,
            extra,
        }
    }
}
