use crate::{
    alloc,
    depot::{
        self,
        queue::{links, resident::Capacity},
    },
};

// SAFETY: `try_layout` admits both extents against this exact Bundle layout once;
// the retained count and lane count remain unchanged through allocation.
unsafe impl<T, L, E> alloc::raw::Shape for Capacity<T, L, E> {
    type Root = depot::raw::Node<T>;
    type Tail = depot::raw::Node<links::raw::Chain>;
    type Extra = E;
    type Last = ();

    fn len(&self) -> usize {
        self.count.get()
    }

    fn tail_len(&self) -> usize {
        self.lanes.get() as usize
    }
}
