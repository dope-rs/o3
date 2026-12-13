use o3::{alloc::tail, mem::Return};
use std::cell::Cell;

#[repr(align(128))]
pub struct Entry<'a> {
    pub index: usize,
    pub value: Cell<usize>,
    pub drops: Cell<Option<&'a Cell<Option<usize>>>>,
}

#[repr(align(64))]
pub struct Header<'a> {
    pub drops: &'a Cell<Option<usize>>,
    pub observed: &'a Cell<Option<Option<usize>>>,
}

impl Entry<'_> {
    pub fn new(index: usize) -> Self {
        Self {
            index,
            value: Cell::new(0),
            drops: Cell::new(None),
        }
    }
}

impl Drop for Entry<'_> {
    fn drop(&mut self) {
        if let Some(drops) = self.drops.get() {
            crate::common::bump(drops);
        }
    }
}

impl Drop for Header<'_> {
    fn drop(&mut self) {
        self.observed.set(Some(self.drops.get()));
        crate::common::bump(self.drops);
    }
}

pub struct Tail<'a>(pub &'a Cell<usize>);

impl<'a> Return for Tail<'a> {
    type Item = tail::raw::Portion<'a, super::Header, u16>;

    fn return_item(self, item: Self::Item) {
        self.0.set(self.0.get() + item.as_slice().len());
    }
}
