use std::{cmp::Ordering, ptr};

use crate::{
    alloc,
    depot::{self, heap},
};

mod sealed;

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

    /// # Safety
    /// The admitted key of `value` is absent and one spot is spare.
    pub unsafe fn append(self, value: (K, P)) -> u32 {
        use heap::raw::Source;

        *self.state = self.len + 1;
        unsafe {
            let at = self.rise(self.len, Self::order(&value));
            sealed::place(&self, at, value);
            at
        }
    }

    /// # Safety
    /// `spot` holds the member with the key of `value`.
    pub unsafe fn replace(self, spot: u32, value: (K, P)) -> (K, P) {
        unsafe { self.update::<false>(spot, value) }
    }

    /// Installs a strictly smaller priority and drops the unused pair.
    ///
    /// # Safety
    /// `spot` holds the member with the key of `value`.
    pub unsafe fn decrease<R, C: alloc::raw::Extent, X>(
        block: &'a mut Block<K, P, R, C, X, INDEXED>,
        spot: u32,
        value: (K, P),
    ) {
        if value.1 < unsafe { block.heap_value(spot as usize) }.1 {
            // SAFETY: the same key still occupies this spot and can only rise.
            unsafe { Self::new(block).update::<true>(spot, value) };
        }
    }

    unsafe fn update<const DECREASE: bool>(self, spot: u32, value: (K, P)) -> (K, P) {
        use heap::raw::Source;

        unsafe {
            let old = sealed::take(self.values, spot);
            let order = if DECREASE {
                Ordering::Less
            } else {
                value.1.cmp(&old.1)
            };
            let at = self.repair(spot, Self::order(&value), order);
            if at != spot {
                sealed::mark(self.spots, value.0, at);
            }
            self.values.add(at as usize).write(value);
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
            let gone = sealed::take(self.values, spot);
            sealed::mark(self.spots, gone.0, u32::MAX);
            if spot != self.len {
                let last = sealed::take(self.values, self.len);
                let at = self.settle(spot, Self::order(&last));
                sealed::place(&self, at, last);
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
            sealed::mark(self.spots, value.as_ref().0, to);
            self.values
                .add(to as usize)
                .copy_from_nonoverlapping(value, 1);
        }
    }
}
