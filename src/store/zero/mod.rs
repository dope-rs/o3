use crate::proof::width;
use std::cell;

mod pristine;
pub(super) use pristine::Pristine;

/// memory full of zeros is a value of this type, said by this crate alone
///
/// ```compile_fail,E0277
/// struct Mine(&'static u8);
/// impl o3::store::zero::Zeroed for Mine {
///     const ZERO: Self = Self(&0);
/// }
/// ```
pub trait Zeroed: Pristine {
    const ZERO: Self;
}

impl<W: Pristine + width::Given<0>> Zeroed for W {
    const ZERO: Self = W::GIVEN;
}

impl<T: Zeroed, const N: usize> Zeroed for [T; N] {
    const ZERO: Self = [const { T::ZERO }; N];
}

impl<T: Zeroed> Zeroed for cell::Cell<T> {
    const ZERO: Self = Self::new(T::ZERO);
}

/// an unsigned integer
pub trait Pod: Zeroed + width::Tallying + width::Given<0> {}

impl<W: Zeroed + width::Tallying + width::Given<0>> Pod for W {}
