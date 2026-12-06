use crate::depot::queue::ring::{self, inline};

/// An exclusive detached slot that can return only to its original owner.
#[must_use]
pub struct Lease<'a, T, const N: usize, P: Copy = ()> {
    pub(in crate::depot::queue::ring) pool: &'a inline::Pool<T, N, P>,
    pub(in crate::depot::queue::ring) index: ring::raw::Index<N>,
}

impl<T, const N: usize, P: Copy> Lease<'_, T, N, P> {
    pub fn get(&self) -> &T {
        ring::raw::Slots::value(self)
    }

    pub fn get_mut(&mut self) -> &mut T {
        ring::raw::Slots::value_mut(self)
    }

    pub fn push_back(self, payload: P) {
        ring::raw::Slots::publish(self, payload)
    }

    pub fn release(self) {
        ring::raw::Slots::release(self)
    }
}

const _: () = {
    let _: [(); size_of::<Lease<'_, u64, 64>>()] = [(); 2 * size_of::<usize>()];
    let _: [(); size_of::<Option<Lease<'_, u64, 64>>>()] = [(); size_of::<Lease<'_, u64, 64>>()];
};
