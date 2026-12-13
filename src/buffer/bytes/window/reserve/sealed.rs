use crate::{
    buffer::{self, bytes::window::reserve, storage::sealed},
    depot::queue::ring,
};

pub(super) fn prefix<const N: usize>(source: &reserve::Ring<N>, len: usize) -> (&[u8], &[u8]) {
    let (start, [front, back]) = ring::raw::runs(source.state.head(), source.buf.len(), len);
    let pointer = source.buf.as_ptr().cast::<u8>();
    // SAFETY: the ring exposes exactly its initialized front and back ranges
    // of this unchanged block allocation.
    unsafe {
        (
            sealed::range(pointer, start, front),
            sealed::range(pointer, 0, back),
        )
    }
}

pub(super) fn append<const N: usize, const S: usize>(
    ring: &mut reserve::Ring<N>,
    slices: &[&[u8]; S],
) {
    use buffer::raw::Transfer as _;

    let mut next = ring.state;
    let capacity = ring.buf.extent().get();
    let pointer = ring.buf.as_mut_ptr().cast::<u8>();
    for &src in slices {
        let (start, [front, back]) = next.extend(capacity, src.len());
        // SAFETY: admission retains disjoint sources and enough vacant storage
        // for both slices in this unchanged block.
        unsafe { sealed::range(src.as_ptr(), 0, front).copy_to(pointer.add(start)) };
        if back != 0 {
            // SAFETY: the same admission leaves this disjoint back range vacant.
            unsafe { sealed::range(src.as_ptr(), front, back).copy_to(pointer) };
        }
    }
    ring.deferred = 0;
    ring.state = next;
}
