use crate::{alloc, depot::heap};

unsafe impl<E, I: Copy, R, C: alloc::raw::Extent, const INDEXED: bool> alloc::raw::Shape
    for heap::raw::Capacity<E, I, R, C, INDEXED>
{
    type Root = E;
    type Tail = I;
    type Extra = R;
    type Last = ();

    fn len(&self) -> usize {
        self.count.len()
    }
}

unsafe impl<E, I: Copy, R, C: alloc::raw::Extent, const INDEXED: bool> alloc::raw::Rows
    for heap::raw::Capacity<E, I, R, C, INDEXED>
{
}
