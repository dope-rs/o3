use std::cell;

use crate::common::Order;
use o3::alloc::{self, Global};

#[repr(align(128))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Aligned(pub u8);

#[repr(align(128))]
pub struct AlignedOrder<'a>(pub Order<'a>);

#[repr(align(128))]
pub struct ZstOrder;

impl Drop for ZstOrder {
    fn drop(&mut self) {
        CALLS.set(CALLS.get() + 1);
    }
}

pub struct Counted(pub u16);

thread_local! {
    pub static CALLS: cell::Cell<usize> = const { cell::Cell::new(0) };
}

impl Default for Counted {
    fn default() -> Self {
        CALLS.set(CALLS.get() + 1);
        Self(7)
    }
}

pub struct Owner<'a> {
    pub drops: &'a cell::Cell<Option<usize>>,
    pub value: Box<usize>,
}

impl<'a> Owner<'a> {
    pub fn new(drops: &'a cell::Cell<Option<usize>>, value: usize) -> Self {
        Self {
            drops,
            value: Box::new(value),
        }
    }

    pub fn grow(values: &mut Vec<Self>, count: usize, reserve: bool) -> Result<(), alloc::Error> {
        if reserve {
            Global.try_reserve(values, count)
        } else {
            Global.try_grow(values, count)
        }
    }
}

impl Drop for Owner<'_> {
    fn drop(&mut self) {
        self.drops.set(
            self.drops
                .get()
                .and_then(|order| order.checked_mul(10)?.checked_add(*self.value)),
        );
    }
}
