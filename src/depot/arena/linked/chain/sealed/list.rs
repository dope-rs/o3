use std::{cell::UnsafeCell, mem::ManuallyDrop};

use crate::alloc::tail;
use crate::depot::arena::linked::chain::{Next, Node};

/// Owns every allocation until its last shared view expires.
#[repr(transparent)]
pub struct List<H, T> {
    head: UnsafeCell<Next<H, T>>,
}

struct Iter<'a, H, T>(Option<tail::raw::View<'a, Node<H, T>, T>>);

impl<H, T> Default for List<H, T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<H, T> List<H, T> {
    pub const fn new() -> Self {
        Self {
            head: UnsafeCell::new(None),
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = tail::raw::View<'_, Node<H, T>, T>> {
        // SAFETY: the view copies the allocation address. Push moves only the owner token.
        Iter(
            unsafe { &*self.head.get() }
                .as_deref()
                .map(tail::raw::View::new),
        )
    }

    pub fn push(
        &self,
        mut block: tail::raw::Block<Node<H, T>, T>,
    ) -> tail::raw::View<'_, Node<H, T>, T> {
        // SAFETY: no user code runs while changing the head. Shared views borrow the
        // stationary allocations, all of which remain owned until exclusive teardown.
        let head = unsafe { &mut *self.head.get() };
        block.header_mut().next = head.take();
        tail::raw::View::new(head.insert(ManuallyDrop::new(block)))
    }
}

impl<H, T> Drop for List<H, T> {
    fn drop(&mut self) {
        let mut next = self.head.get_mut().take();
        while let Some(held) = next {
            let mut owner = ManuallyDrop::into_inner(held);
            next = owner.header_mut().next.take();
        }
    }
}

impl<'a, H, T> Iterator for Iter<'a, H, T> {
    type Item = tail::raw::View<'a, Node<H, T>, T>;

    fn next(&mut self) -> Option<Self::Item> {
        let view = self.0?;
        self.0 = view.header().next.as_deref().map(tail::raw::View::new);
        Some(view)
    }
}

const _: () = {
    assert!(size_of::<tail::raw::Block<Node<usize, usize>, usize>>() == size_of::<usize>());
    assert!(size_of::<List<usize, usize>>() == size_of::<usize>());
    assert!(size_of::<tail::raw::View<'_, Node<usize, usize>, usize>>() == size_of::<usize>());
    assert!(size_of::<Iter<'_, usize, usize>>() == size_of::<usize>());
};
