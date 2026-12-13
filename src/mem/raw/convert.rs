use std::{convert::Infallible, mem::MaybeUninit};

/// # Safety
/// Preserve the owner, visible range, resident capacity, and owner lifetimes.
/// Allocate, copy, and clone nothing; do not introduce sharing.
pub unsafe trait Convert<T, const BRANCH: u8 = 0> {
    fn into(self) -> T;

    /// # Safety
    /// `source` owns one initialized, unpinned Self without loans; `place` is disjoint uninitialized storage.
    /// Consume source once with `into`'s value and destruction effects; never access or drop source again.
    unsafe fn take_into(source: *mut Self, place: &mut MaybeUninit<T>)
    where
        Self: Sized,
    {
        place.write(<Self as Convert<T, BRANCH>>::into(unsafe { source.read() }));
    }
}

// SAFETY: identity retains the complete original value and its byte storage.
unsafe impl<T> Convert<T> for T {
    fn into(self) -> T {
        self
    }
}

// SAFETY: Infallible has no values, so conversion cannot move owners or bytes,
// alter ranges or residency, or allocate, copy, clone or introduce sharing.
unsafe impl Convert<()> for Infallible {
    fn into(self) {
        match self {}
    }
}

// SAFETY: the selected variant owns this unchanged value and its complete storage.
unsafe impl<L, R> Convert<crate::base::Either<L, R>, 1> for L {
    fn into(self) -> crate::base::Either<L, R> {
        crate::base::Either::Left(self)
    }
}

// SAFETY: the selected variant owns this unchanged value and its complete storage.
unsafe impl<L, R> Convert<crate::base::Either<L, R>, 2> for R {
    fn into(self) -> crate::base::Either<L, R> {
        crate::base::Either::Right(self)
    }
}
