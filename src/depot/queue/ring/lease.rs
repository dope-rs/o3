use crate::depot::queue::ring;

/// One reservation, consumed by publication or explicit capacity release.
#[must_use = "publish the reserved value or release its capacity"]
pub struct Lease<'a, T> {
    pub(super) pool: &'a ring::Pool<T>,
}

impl<T> Lease<'_, T> {
    pub fn push_back(self, value: T) {
        ring::raw::Storage::publish::<false>(self, value);
    }

    pub fn push_front(self, value: T) {
        ring::raw::Storage::publish::<true>(self, value);
    }

    pub fn release(self) {
        let free = self.pool.storage.free();
        free.set(free.get() + 1);
    }
}

const _: () = {
    assert!(size_of::<Lease<'static, u64>>() == size_of::<usize>());
    assert!(size_of::<Option<Lease<'static, u64>>>() == size_of::<Lease<'static, u64>>());
};
