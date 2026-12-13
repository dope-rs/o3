use std::marker;

pub(in crate::alloc::raw) struct Tail<R, T> {
    pub(in crate::alloc::raw) prior: R,
    pub(in crate::alloc::raw) len: usize,
    pub(in crate::alloc::raw) value: marker::PhantomData<fn() -> T>,
}

impl<R: crate::alloc::raw::Recipe, T> crate::alloc::raw::Recipe for Tail<R, T> {
    type Fields = crate::alloc::raw::Tail<R::Fields, T>;

    fn try_build(self) -> Result<crate::alloc::raw::Bundle<Self::Fields>, crate::alloc::Overflow> {
        self.prior.try_build()?.try_tail::<T>(self.len)
    }

    unsafe fn build(self) -> crate::alloc::raw::Bundle<Self::Fields> {
        unsafe { self.prior.build().tail::<T>(self.len) }
    }
}
