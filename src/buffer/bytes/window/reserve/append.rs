use crate::buffer::{
    bytes::window::reserve::{self, sealed},
    write::consume::Error,
};

/// Exact source slices admitted while preserving the ring's terminal state.
#[must_use = "call commit to publish the admitted sources"]
pub struct Append<'a, 'source, const N: usize, const S: usize> {
    ring: &'a mut reserve::Ring<N>,
    slices: [&'source [u8]; S],
}

impl<'a, 'source, const N: usize, const S: usize> Append<'a, 'source, N, S> {
    pub fn try_new(
        ring: &'a mut reserve::Ring<N>,
        slices: [&'source [u8]; S],
        limit: usize,
    ) -> Result<Self, Error> {
        Error::checked_end(ring.len(), ring.limit().min(limit), &slices)?;
        Ok(Self { ring, slices })
    }

    pub fn commit(self) {
        if S != 0 {
            sealed::append(self.ring, &self.slices);
        }
    }
}

const _: () = {
    assert!(size_of::<Append<'static, 'static, 17, 1>>() == 3 * size_of::<usize>());
    assert!(size_of::<Option<Append<'static, 'static, 17, 1>>>() == 3 * size_of::<usize>());
};
