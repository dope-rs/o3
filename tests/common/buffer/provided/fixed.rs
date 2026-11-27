use std::num::NonZero;

use o3::buffer;

use crate::common::buffer::provided::Item;

pub struct Native(pub [std::cell::UnsafeCell<[u8; 4]>; 2]);

// SAFETY: each BID selects its own fixed cell; callers retain exclusive native custody.
unsafe impl buffer::storage::provided::native::Context for Native {
    fn resident(&self) -> NonZero<u32> {
        NonZero::<u32>::MIN.saturating_add(3)
    }

    unsafe fn project(&self, bid: u16, len: usize) -> &mut [u8] {
        // SAFETY: native admission bounds BID and len and grants this cell exclusively.
        unsafe { (&mut *self.0.get_unchecked(usize::from(bid)).get()).get_unchecked_mut(..len) }
    }
}

#[derive(Debug)]
pub struct Fixed {
    pub len: usize,
    pub resident: NonZero<u32>,
}

impl buffer::raw::Fixed<Item<'_>> for Fixed {
    fn resident(&self) -> NonZero<u32> {
        self.resident
    }

    unsafe fn project<'a, 'id>(
        &'a self,
        item: &'a mut Item<'_>,
        limit: buffer::raw::Limit<'id>,
    ) -> buffer::raw::Projection<'a, 'id> {
        // SAFETY: admission supplies this context's initialized prefix within
        // both the original item's extent and its fixed resident ceiling.
        unsafe { limit.project(item.bytes_mut().get_unchecked_mut(..self.len)) }
    }
}
