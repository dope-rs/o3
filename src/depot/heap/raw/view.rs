use std::{cmp, ptr};

use crate::{
    alloc,
    depot::{self, heap},
};

type Block<K, P, R, C, X, const INDEXED: bool> =
    alloc::raw::Block<heap::raw::Capacity<(K, P), u32, R, C, INDEXED>, u32, X>;

pub struct View<'a, K, P, const INDEXED: bool> {
    values: ptr::NonNull<(K, P)>,
    spots: ptr::NonNull<u32>,
    len: u32,
    state: &'a mut u32,
}

impl<'a, K: depot::raw::Address, P: Ord, const INDEXED: bool> View<'a, K, P, INDEXED> {
    pub fn new<R, C: alloc::raw::Extent, X>(block: &'a mut Block<K, P, R, C, X, INDEXED>) -> Self {
        let (state, values, spots) = block.parts_mut();
        Self {
            values: ptr::NonNull::from(values).cast(),
            spots: ptr::NonNull::from(spots).cast(),
            len: *state,
            state,
        }
    }

    fn order((key, rank): &(K, P)) -> heap::raw::Tied<'_, P, heap::raw::Tie<'_, K, INDEXED>> {
        heap::raw::Tied(rank, heap::raw::Tie(key))
    }

    unsafe fn take(&self, spot: u32) -> (K, P) {
        unsafe { self.values.add(spot as usize).read() }
    }

    unsafe fn mark(&self, key: K, spot: u32) {
        unsafe { self.spots.add(key.index()).write(spot) };
    }

    unsafe fn place(&self, spot: u32, value: (K, P)) {
        unsafe {
            self.mark(value.0, spot);
            self.values.add(spot as usize).write(value);
        }
    }

    /// # Safety
    /// The admitted key of `value` is absent and one spot is spare.
    pub unsafe fn append(self, value: (K, P)) -> u32 {
        use heap::raw::Source;

        *self.state = self.len + 1;
        unsafe {
            let at = self.rise(self.len, Self::order(&value));
            self.place(at, value);
            at
        }
    }

    /// # Safety
    /// `spot` holds the member with the key of `value`.
    pub unsafe fn replace(self, spot: u32, value: (K, P)) -> (K, P) {
        use heap::raw::Source;

        unsafe {
            let old = self.take(spot);
            let rank = Self::order(&value);
            match value.1.cmp(&old.1) {
                cmp::Ordering::Less => {
                    let at = self.rise(spot, rank);
                    self.place(at, value);
                }
                cmp::Ordering::Equal => self.values.add(spot as usize).write(value),
                cmp::Ordering::Greater => {
                    let at = self.sink(spot, rank);
                    self.place(at, value);
                }
            }
            old
        }
    }

    /// # Safety
    /// `spot` holds a member.
    pub unsafe fn remove(mut self, spot: u32) -> (K, P) {
        use heap::raw::Source;

        self.len -= 1;
        *self.state = self.len;
        unsafe {
            let gone = self.take(spot);
            self.mark(gone.0, u32::MAX);
            if spot != self.len {
                let last = self.take(self.len);
                let at = self.settle(spot, Self::order(&last));
                self.place(at, last);
            }
            gone
        }
    }
}

impl<K: depot::raw::Address, P: Ord, const INDEXED: bool> heap::raw::Source
    for View<'_, K, P, INDEXED>
{
    type Rank<'a>
        = heap::raw::Tied<'a, P, heap::raw::Tie<'a, K, INDEXED>>
    where
        Self: 'a;

    fn len(&self) -> u32 {
        self.len
    }

    unsafe fn rank(&self, spot: u32) -> Self::Rank<'_> {
        Self::order(unsafe { self.values.add(spot as usize).as_ref() })
    }

    unsafe fn shift(&self, from: u32, to: u32) {
        unsafe {
            let value = self.values.add(from as usize);
            self.mark(value.as_ref().0, to);
            self.values.add(to as usize).copy_from_nonoverlapping(value, 1);
        }
    }
}

