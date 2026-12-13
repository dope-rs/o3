use std::{mem, ptr};

use crate::alloc::{self, array, tail};

/// Allocation with no initialized header or tail.
#[must_use = "initialize the allocation or release it"]
pub struct Uninit<H, T, N: alloc::raw::TailExtent = usize> {
    pub(in crate::alloc::tail) memory: ptr::NonNull<tail::raw::Prefix<H, T, N>>,
    pub(in crate::alloc::tail) layout: tail::Plan<H, T, N>,
}

impl<H, T, N: alloc::raw::TailExtent> Uninit<H, T, N> {
    pub fn init(self, header: H) -> tail::raw::Block<H, mem::MaybeUninit<T>, N> {
        let owner = mem::ManuallyDrop::new(self);
        // SAFETY: the exact allocation has an aligned, exclusively owned vacant prefix.
        unsafe {
            owner.memory.write(tail::raw::Prefix {
                header,
                plan: owner.layout,
            })
        };
        tail::raw::Block {
            pointer: owner.memory.cast(),
        }
    }

    pub fn fill(self, header: H) -> array::raw::Fill<tail::raw::Headed<H, T, N>> {
        let extent = self.layout.value;
        array::raw::Fill::new(tail::raw::Headed {
            block: self.init(header),
            extent,
        })
    }

    pub fn repeat(self, header: H, value: T) -> tail::raw::Block<H, T, N>
    where
        T: Copy,
    {
        let mut block = self.init(header);
        block.as_mut_slice().fill(mem::MaybeUninit::new(value));
        tail::raw::Sealed(block).finish()
    }
}

impl<H, T, N: alloc::raw::TailExtent> Drop for Uninit<H, T, N> {
    fn drop(&mut self) {
        // SAFETY: the allocation has this exact layout and contains no live values.
        unsafe { alloc::raw::Layout::deallocate(self.layout.layout(), self.memory) };
    }
}
