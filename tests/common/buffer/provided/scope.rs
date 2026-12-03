use std::{cell::Cell, num};

use o3::buffer;

use crate::common::Counted;

#[derive(Debug)]
pub struct Item<'a>(pub [u8; 4], pub Counted<&'a Cell<Option<usize>>>);

impl AsMut<[u8]> for Item<'_> {
    fn as_mut(&mut self) -> &mut [u8] {
        &mut self.0
    }
}

pub struct Context;

impl buffer::raw::Fixed<Item<'_>> for Context {
    fn resident(&self) -> num::NonZero<u32> {
        num::NonZero::<u32>::MIN.saturating_add(3)
    }
    unsafe fn project<'a, 'id>(
        &'a self,
        item: &'a mut Item<'_>,
        limit: buffer::raw::Limit<'id>,
    ) -> buffer::raw::Projection<'a, 'id> {
        // SAFETY: this fixed item owns exactly the four bytes of the resident ceiling.
        unsafe { limit.project(&mut item.0) }
    }
}
