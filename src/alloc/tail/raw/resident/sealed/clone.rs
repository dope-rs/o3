use crate::alloc::{self, tail};

impl<H, T, N: alloc::raw::TailExtent> Clone for tail::raw::Resident<'_, H, T, N> {
    fn clone(&self) -> Self {
        *self
    }
}
