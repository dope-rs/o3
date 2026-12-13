use crate::alloc::{self, tail};

impl<H, T, N: alloc::raw::TailExtent> Clone for tail::raw::View<'_, H, T, N> {
    fn clone(&self) -> Self {
        *self
    }
}
