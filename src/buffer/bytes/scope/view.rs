use std::{marker, num, ops};

use crate::buffer::{bytes::scope, storage::range, write::consume};

/// A real source borrow carrying its immutable owner's identity.
#[derive(Clone, Copy)]
pub struct View<'a, 'id> {
    pub(in crate::buffer::bytes::scope) bytes: &'a [u8],
    pub(in crate::buffer::bytes::scope) brand: marker::PhantomData<*mut &'id ()>,
}

impl<'a, 'id> View<'a, 'id> {
    pub const fn as_slice(&self) -> &'a [u8] {
        self.bytes
    }

    pub fn try_get(self, bounds: ops::Range<usize>) -> Result<scope::Range<'id>, range::Error> {
        range::Error::check(&bounds, self.bytes.len())?;
        Ok(scope::Range::new(self, bounds))
    }

    /// Borrows an exact prefix and binds its remaining range to this same owner.
    pub fn try_split_at(
        self,
        count: num::NonZero<usize>,
    ) -> Result<(&'a [u8], &'a [u8], scope::Range<'id>), consume::Error> {
        let (prefix, tail) = self
            .bytes
            .split_at_checked(count.get())
            .ok_or_else(|| consume::Error::new(count, self.bytes.len()))?;
        Ok((
            prefix,
            tail,
            scope::Range::new(self, count.get()..self.bytes.len()),
        ))
    }
}

impl<'id> scope::Source for View<'_, 'id> {
    type Selection = scope::Range<'id>;

    fn select(self, bytes: &[u8]) -> Option<Self::Selection> {
        Some(scope::Range::new(
            self,
            self.bytes.subslice_range(bytes)?.into(),
        ))
    }
}

const _: () = assert!(size_of::<View<'static, 'static>>() == 2 * size_of::<usize>());
