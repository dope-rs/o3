use std::{mem::MaybeUninit, ptr::NonNull};

use crate::{
    alloc,
    depot::{
        self,
        capacity::Count,
        heap::{
            self,
            keyed::{Storage, Table},
        },
        queue::links::Index,
    },
};

pub(super) mod fair;
pub(super) mod queues;

pub(super) fn position<P, R, X>(table: &Table<Index, P, R, X>, key: Index) -> u32 {
    unsafe { table.block.position(key) }
}

pub(super) fn first<K: depot::raw::Address, P, R, X, C: alloc::raw::Extent, const D: bool>(
    block: &Storage<K, P, R, X, C, D>,
) -> Option<&(K, P)> {
    unsafe { block.heap_first() }
}

pub(super) fn member<K: depot::raw::Address, P, R, X, C: alloc::raw::Extent, const D: bool>(
    block: &Storage<K, P, R, X, C, D>,
    index: u32,
) -> &(K, P) {
    unsafe { block.heap_value(index as usize) }
}

pub(super) fn resident<K: depot::raw::Address, P, R, C: alloc::raw::Extent, const D: bool>(
    block: &mut Storage<K, P, R, NonNull<R>, C, D>,
    key: K,
) -> &mut R {
    unsafe { block.resident_mut(key) }
}

pub(super) fn lane<K: depot::raw::Address, P, L: Copy>(
    block: &mut Storage<K, P, MaybeUninit<L>, NonNull<MaybeUninit<L>>, Count, true>,
    key: K,
) -> &mut L {
    unsafe { resident(block, key).assume_init_mut() }
}

pub(super) fn insert<K: depot::raw::Address, P: Ord, R, X, C: alloc::raw::Extent, const D: bool>(
    block: &mut Storage<K, P, R, X, C, D>,
    key: K,
    value: P,
) -> u32 {
    unsafe { heap::raw::View::new(block).append((key, value)) }
}

pub(super) fn replace<
    const EARLIER: bool,
    K: depot::raw::Address,
    P: Ord,
    R,
    X,
    C: alloc::raw::Extent,
    const D: bool,
>(
    block: &mut Storage<K, P, R, X, C, D>,
    index: u32,
    value: (K, P),
) {
    if EARLIER {
        unsafe { heap::raw::View::decrease(block, index, value) };
    } else {
        unsafe { heap::raw::View::new(block).replace(index, value) };
    }
}

pub(super) fn remove<K: depot::raw::Address, P: Ord, R, X, C: alloc::raw::Extent, const D: bool>(
    block: &mut Storage<K, P, R, X, C, D>,
    index: u32,
) -> (K, P) {
    unsafe { heap::raw::View::new(block).remove(index) }
}

pub(super) fn retire<K, P, R, X, C: alloc::raw::Extent, const D: bool>(
    block: &mut Storage<K, P, R, X, C, D>,
) {
    let (len, entries, _) = block.parts_mut();
    // SAFETY: every repair leaves exactly this dense prefix initialized.
    unsafe {
        entries
            .get_unchecked_mut(..*len as usize)
            .assume_init_drop()
    };
}
