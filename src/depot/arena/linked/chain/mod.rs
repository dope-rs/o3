use crate::alloc::tail;
use std::mem::ManuallyDrop;

pub(in crate::depot::arena) mod raw;
pub use sealed::list::List;
mod sealed;

type Next<H, T> = Option<ManuallyDrop<tail::raw::Block<Node<H, T>, T>>>;

/// Header and successor stored in one chain allocation.
#[repr(C)]
pub struct Node<H, T> {
    next: Next<H, T>,
    pub value: H,
}

impl<H, T> Node<H, T> {
    pub const fn new(value: H) -> Self {
        Self { next: None, value }
    }
}
