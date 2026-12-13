use crate::alloc::{self, tail};

impl<H, T, N: alloc::raw::TailExtent> Drop for tail::raw::Uninit<H, T, N> {
    fn drop(&mut self) {
        // SAFETY: the allocation has this exact layout and contains no live values.
        unsafe { alloc::raw::Layout::deallocate(self.layout.layout(), self.memory) };
    }
}
