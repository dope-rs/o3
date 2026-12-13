use std::{cell::UnsafeCell, mem::ManuallyDrop};

use crate::alloc::tail;
use crate::depot::arena::linked::chain::{self, Node};

/// Owns every allocation until its last shared view expires.
#[repr(transparent)]
pub struct List<A: chain::raw::Blocks> {
    head: UnsafeCell<Option<ManuallyDrop<A>>>,
}

struct Iter<'a, A: chain::raw::Blocks + 'a>(Option<A::View<'a>>);

impl<A: chain::raw::Blocks> Default for List<A> {
    fn default() -> Self {
        Self::new()
    }
}

impl<A: chain::raw::Blocks> List<A> {
    pub const fn new() -> Self {
        Self {
            head: UnsafeCell::new(None),
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = A::View<'_>> {
        // SAFETY: the view copies the allocation address. Push moves only the owner token.
        Iter::<A>(unsafe { &*self.head.get() }.as_deref().map(A::view))
    }

    pub fn push(&self, mut block: A) -> A::View<'_> {
        // SAFETY: no user code runs while changing the head. Shared views borrow the
        // stationary allocations, all of which remain owned until exclusive teardown.
        let head = unsafe { &mut *self.head.get() };
        *block.link() = head.take();
        head.insert(ManuallyDrop::new(block)).view()
    }
}

impl<A: chain::raw::Blocks> Drop for List<A> {
    fn drop(&mut self) {
        let mut head = self.head.get_mut().take();
        while let Some(held) = head {
            let mut owner = ManuallyDrop::into_inner(held);
            head = owner.link().take();
        }
    }
}

impl<'a, A: chain::raw::Blocks + 'a> Iterator for Iter<'a, A> {
    type Item = A::View<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        let view = self.0?;
        self.0 = A::successor(view).map(A::view);
        Some(view)
    }
}

const _: () = {
    type Block = tail::raw::Block<Node<usize, usize>, usize>;
    assert!(size_of::<Block>() == size_of::<usize>());
    assert!(size_of::<List<Block>>() == size_of::<usize>());
    assert!(size_of::<tail::raw::View<'_, Node<usize, usize>, usize>>() == size_of::<usize>());
    assert!(size_of::<Iter<'_, Block>>() == size_of::<usize>());
};
