use std::{num::NonZero, slice};

use crate::alloc::tail;

pub struct Portion<'a, H, T> {
    view: tail::raw::View<'a, H, T>,
    count: NonZero<u32>,
}

impl<'a, H, T> Portion<'a, H, T> {
    pub fn try_new(view: tail::raw::View<'a, H, T>, count: NonZero<u32>) -> Option<Self> {
        (count.get() as usize <= view.len()).then_some(Self { view, count })
    }

    pub fn header(&self) -> &'a H {
        self.view.header()
    }

    pub const fn count(&self) -> NonZero<u32> {
        self.count
    }

    pub fn as_slice(&self) -> &'a [T] {
        unsafe { slice::from_raw_parts(self.view.data().as_ptr(), self.count.get() as usize) }
    }
}
