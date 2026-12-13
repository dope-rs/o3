use std::{borrow::BorrowMut, ptr::NonNull};

use crate::{
    base::num::bounded,
    buffer::{self, write, write::consume},
};

pub struct Block<'a, 'o, const N: usize>(
    pub(in crate::buffer::write) &'a mut write::Staged<'o, usize>,
);

impl<const N: usize> Block<'_, '_, N> {
    pub fn write(self, bytes: [u8; N], used: bounded::Usize<N>) {
        let out = self.0;
        let base = out.out.spare_capacity_mut().as_mut_ptr();
        let target = base.wrapping_add(out.len).cast();
        let end = out.len + used.get();
        unsafe { write::raw::publish((&mut out.len, target), bytes.as_slice(), end) };
    }
}

pub struct Pair<'s, D> {
    owner: D,
    cursor: Cursor<'s>,
    end: usize,
}

struct Cursor<'s> {
    input: &'s [u8],
    target: NonNull<u8>,
}

pub struct Parts<'a, 's> {
    cursor: &'a mut Cursor<'s>,
    floor: usize,
}

pub struct Grant<'a, 's, const N: usize>(&'a mut Cursor<'s>);

impl<'s, 'o, N: buffer::raw::Length> Pair<'s, &'o mut N> {
    pub fn try_new<const H: usize, const E: usize, const K: usize>(
        out: &'o mut write::raw::Slice<'_, impl BorrowMut<N>, N>,
        head: &[u8; H],
        extra: &[u8; E],
        key: &[u8; K],
        input: &'s [u8],
    ) -> Result<Self, consume::Error> {
        use buffer::raw::Transfer as _;
        use write::raw::Writer as _;

        const { assert!(H + E + K <= isize::MAX as usize) }
        let width = H + E + K;
        let total = width + input.len();
        let (owner, spare) = out.parts();
        consume::Error::check(total, spare.len())?;
        let base = NonNull::from(spare).cast::<u8>();
        let target = unsafe {
            [head.as_slice(), extra, key].copy_to(base.as_ptr());
            base.add(width)
        };
        let end = owner.into_usize() + total;
        Ok(Self {
            owner,
            cursor: Cursor { input, target },
            end,
        })
    }

    pub fn commit(self) {
        *self.owner = N::from_usize(self.end - self.cursor.input.len());
    }

    pub fn copy(self) {
        let Cursor { input, target } = self.cursor;
        unsafe { write::raw::publish((self.owner, target.as_ptr()), input, self.end) };
    }
}

impl<'s, 'v> From<write::Suffix<'v, 's>> for Pair<'s, &'v mut Vec<u8>> {
    fn from(suffix: write::Suffix<'v, 's>) -> Self {
        let (owner, input) = suffix.into_parts();
        let target = NonNull::from(owner.spare_capacity_mut()).cast();
        Self {
            owner,
            cursor: Cursor { input, target },
            end: input.len(),
        }
    }
}

impl Pair<'_, &mut Vec<u8>> {
    pub fn append(self) {
        super::Filled(self.owner, self.end - self.cursor.input.len()).publish();
    }
}

impl<'s, D> Pair<'s, D> {
    pub fn parts(&mut self) -> Parts<'_, 's> {
        Parts {
            cursor: &mut self.cursor,
            floor: 0,
        }
    }
}

impl<'s> Parts<'_, 's> {
    pub fn len(&self) -> usize {
        self.cursor.input.len() - self.floor
    }

    pub fn is_empty(&self) -> bool {
        self.cursor.input.len() == self.floor
    }

    pub fn align_offset<const N: usize>(&self) -> usize {
        const { assert!(N.is_power_of_two()) }
        self.cursor.target.as_ptr().align_offset(N)
    }

    pub fn prefix(&mut self, len: usize) -> Parts<'_, 's> {
        let floor = self.cursor.input.len().saturating_sub(len).max(self.floor);
        Parts {
            cursor: self.cursor,
            floor,
        }
    }

    pub fn take<const N: usize>(&mut self) -> Option<(&'s [u8; N], Grant<'_, 's, N>)> {
        const { assert!(N > 0) }
        if self.len() < N {
            return None;
        }
        let chunk = unsafe { &*self.cursor.input.as_ptr().cast::<[u8; N]>() };
        Some((chunk, Grant(self.cursor)))
    }
}

impl<const N: usize> Grant<'_, '_, N> {
    pub fn write(self, bytes: [u8; N]) {
        let cursor = self.0;
        unsafe {
            cursor.target.cast::<[u8; N]>().as_ptr().write(bytes);
            cursor.target = cursor.target.add(N);
            cursor.input = cursor.input.get_unchecked(N..);
        }
    }
}
