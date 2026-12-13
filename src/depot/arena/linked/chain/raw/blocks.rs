use crate::alloc::tail;
use crate::depot::arena::linked::chain::{Next, Node};
use std::mem::ManuallyDrop;

/// # Safety
/// Own a fresh, disjoint link. Views must survive owner moves. Operations must not reenter.
pub unsafe trait Blocks: Sized {
    type View<'a>: Copy
    where
        Self: 'a;

    fn view(&self) -> Self::View<'_>;
    fn successor<'a>(view: Self::View<'a>) -> Option<&'a Self>
    where
        Self: 'a;
    fn link(&mut self) -> &mut Option<ManuallyDrop<Self>>;
}

unsafe impl<H, T> Blocks for tail::raw::Block<Node<H, T>, T> {
    type View<'a>
        = tail::raw::View<'a, Node<H, T>, T>
    where
        Self: 'a;

    fn view(&self) -> Self::View<'_> {
        tail::raw::View::new(self)
    }

    fn successor<'a>(view: Self::View<'a>) -> Option<&'a Self>
    where
        Self: 'a,
    {
        view.header().next.as_deref()
    }

    fn link(&mut self) -> &mut Next<H, T> {
        let node = self.view().as_ptr().cast::<Node<H, T>>();
        unsafe { &mut (*node.as_ptr()).next }
    }
}
