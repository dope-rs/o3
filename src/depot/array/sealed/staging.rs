use crate::base::marker::ThreadBound;
use std::{mem::MaybeUninit, ops::Deref};

#[repr(C)]
struct Pair<T, U, const N: usize> {
    first: [MaybeUninit<T>; N],
    second: [MaybeUninit<U>; N],
}

pub struct Staging<'a, T: Copy, const N: usize> {
    rows: &'a mut [MaybeUninit<T>; N],
    len: usize,
    _bound: ThreadBound,
}

pub struct Merge<'p, 'a, T: Copy, const N: usize> {
    target: &'p mut Staging<'a, T, N>,
    total: usize,
    pending: usize,
}

impl<'a, T: Copy, const N: usize> Staging<'a, T, N> {
    fn empty(rows: &'a mut [MaybeUninit<T>; N]) -> Self {
        Self {
            rows,
            len: 0,
            _bound: ThreadBound::NEW,
        }
    }

    pub fn pair<U: Copy, const W: usize, const M: usize>(
        rows: &'a mut [MaybeUninit<[usize; W]>; M],
    ) -> (Self, Staging<'a, U, N>) {
        const {
            assert!(size_of::<Pair<T, U, N>>() <= size_of::<[[usize; W]; M]>());
            assert!(align_of::<Pair<T, U, N>>() <= align_of::<usize>());
        }
        let pair = unsafe { &mut *rows.as_mut_ptr().cast::<Pair<T, U, N>>() };
        (
            Self::empty(&mut pair.first),
            Staging::empty(&mut pair.second),
        )
    }

    pub fn clear(&mut self) {
        self.len = 0;
    }

    pub fn try_push(&mut self, value: T, limit: usize) -> Result<(), T> {
        if self.len >= N.min(limit) {
            return Err(value);
        }
        self.rows[self.len].write(value);
        self.len += 1;
        Ok(())
    }

    pub fn advance(&mut self, count: usize) {
        if count >= self.len {
            self.len = 0;
        } else if count != 0 {
            self.rows.copy_within(count..self.len, 0);
            self.len -= count;
        }
    }

    pub fn try_merge(&mut self, count: usize) -> Option<Merge<'_, 'a, T, N>> {
        if count > N - self.len {
            return None;
        }
        Some(Merge {
            total: self.len + count,
            pending: count,
            target: self,
        })
    }
}

impl<T: Copy, const N: usize> Deref for Staging<'_, T, N> {
    type Target = [T];

    fn deref(&self) -> &[T] {
        unsafe { self.rows.get_unchecked(..self.len).assume_init_ref() }
    }
}

impl<T: Copy, const N: usize> Merge<'_, '_, T, N> {
    pub fn before(&self) -> &[T] {
        self.target
    }

    pub fn insert(&mut self, at: usize, value: T) -> Result<(), T> {
        let end = self.target.len;
        if self.pending == 0 || at > end {
            return Err(value);
        }
        if at < end {
            self.target.rows.copy_within(at..end, at + self.pending);
        }
        self.pending -= 1;
        self.target.rows[at + self.pending].write(value);
        self.target.len = if self.pending == 0 { self.total } else { at };
        Ok(())
    }
}
