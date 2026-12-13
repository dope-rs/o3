use std::{mem, num::NonZero, ops, ptr};

use crate::depot::{
    Bounds,
    array::{
        self, Len, Vacancy,
        copy::{IntoIter, Sift},
        init, sealed,
    },
};

/// An inline vector without drop glue.
#[derive(Copy, Debug)]
#[repr(C)]
pub struct Vec<T, const N: usize> {
    pub(in crate::depot::array) len: Len<N>,
    pub(in crate::depot::array) entries: [mem::MaybeUninit<T>; N],
}

impl<T, const N: usize> Vec<T, N> {
    pub(in crate::depot::array) fn take_entries(&mut self) -> &mut [mem::MaybeUninit<T>] {
        mem::replace(&mut self.len, Len::ZERO).prefix_mut(&mut self.entries)
    }

    pub fn vacancy(&mut self) -> Option<array::Vacant<'_, T, N>> {
        let slot = self.len.vacancy()?;
        Some(array::Vacant { raw: self, slot })
    }

    /// Returns the initialized-prefix length with its fixed capacity attached.
    pub const fn extent(&self) -> Len<N> {
        self.len
    }

    pub fn pop(&mut self) -> Option<T> {
        let last = Vacancy::<N>(NonZero::new(self.len.0)?);
        self.len = Len(last.index() as u32);
        // SAFETY: the shortened position held the initialized last value.
        Some(unsafe { last.get(&self.entries).assume_init_read() })
    }
}

impl<T: Copy, const N: usize> Clone for Vec<T, N> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T: Copy, const N: usize> Vec<T, N> {
    /// Joins this initialized prefix and an optional suffix, copying only live entries.
    pub fn try_concat(&self, tail: Option<&Self>) -> Result<Self, Bounds> {
        let start = self.len.get();
        let len = match tail {
            Some(tail) => Len::try_from(start + tail.len.get())?,
            None => self.len,
        };
        let mut out = mem::MaybeUninit::<Self>::uninit();
        let target = out.as_mut_ptr();
        // SAFETY: len admits both initialized slices in order. The fresh target is
        // disjoint from them and its remaining entries permit uninitialized bytes.
        unsafe {
            let entries = (&raw mut (*target).entries).cast::<T>();
            ptr::copy_nonoverlapping(self.as_ptr(), entries, start);
            if let Some(tail) = tail {
                ptr::copy_nonoverlapping(tail.as_ptr(), entries.add(start), tail.len.get());
            }
            (&raw mut (*target).len).write(len);
            Ok(out.assume_init())
        }
    }

    /// Maps a source prefix and its bounded positions into this copy-only array.
    pub fn map_from<'a, U: Copy>(
        &mut self,
        source: &'a Vec<U, N>,
    ) -> init::Fill<'_, T, impl Iterator<Item = (Vacancy<N>, &'a U)> + use<'a, T, U, N>, N> {
        self.len = Len::ZERO;
        init::Fill {
            raw: self,
            source: source.len.positions().zip(&**source),
        }
    }

    pub const fn new() -> Self {
        sealed::from_prefix([])
    }

    pub fn from_one(value: T) -> Self {
        sealed::from_prefix([value])
    }

    pub fn sift(&mut self) -> Sift<'_, T, N> {
        Sift {
            values: self,
            read: 0,
            kept: 0,
        }
    }
}

impl<T: Copy, const N: usize> Default for Vec<T, N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: Copy, const N: usize> From<[T; N]> for Vec<T, N> {
    fn from(values: [T; N]) -> Self {
        Self {
            len: Len::MAX,
            entries: mem::MaybeUninit::new(values).into(),
        }
    }
}

impl<T, const N: usize> ops::Deref for Vec<T, N> {
    type Target = [T];

    fn deref(&self) -> &Self::Target {
        // SAFETY: source.len counts its initialized prefix.
        unsafe { self.len.prefix(&self.entries).assume_init_ref() }
    }
}

impl<T, const N: usize> ops::DerefMut for Vec<T, N> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        // SAFETY: the exclusively borrowed vector owns its entire initialized prefix.
        unsafe { self.len.prefix_mut(&mut self.entries).assume_init_mut() }
    }
}

impl<T: Copy, const N: usize> IntoIterator for Vec<T, N> {
    type IntoIter = IntoIter<T, N>;
    type Item = T;

    fn into_iter(self) -> Self::IntoIter {
        IntoIter::new(self)
    }
}
