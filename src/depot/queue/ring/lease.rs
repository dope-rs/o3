use crate::depot::queue::ring;

/// One reservation, consumed by publication or explicit capacity release.
#[must_use = "publish the reserved value or release its capacity"]
pub struct Lease<'a, T> {
    pub(in crate::depot::queue::ring) pool: &'a ring::Pool<T>,
}

impl<T> Lease<'_, T> {
    pub fn push_back(self, value: T) {
        self.pool.state.set(self.write::<false>(value));
    }

    pub fn push_front(self, value: T) {
        self.pool.state.set(self.write::<true>(value));
    }

    fn write<const FRONT: bool>(&self, value: T) -> ring::State<u32> {
        let pool = self.pool;
        let mut state = pool.state.get();
        // SAFETY: this affine lease owns one vacant slot; the pool lends no payload references.
        let index = unsafe { state.push::<FRONT>(pool.capacity()) };
        unsafe {
            pool.block
                .as_ptr()
                .add(index)
                .cast_mut()
                .cast::<T>()
                .write(value)
        };
        state
    }

    pub fn release(self) {
        let Self { pool } = self;
        let free = pool.block.state();
        free.set(free.get() + 1);
    }
}

const _: () = {
    assert!(size_of::<Lease<'static, u64>>() == size_of::<usize>());
    assert!(size_of::<Option<Lease<'static, u64>>>() == size_of::<Lease<'static, u64>>());
};
