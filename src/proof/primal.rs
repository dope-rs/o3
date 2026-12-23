use std::mem;

/// a type with an empty value
pub trait Primal: Sized {
    const BLANK: Self;
}

impl Primal for () {
    const BLANK: Self = ();
}
impl Primal for String {
    const BLANK: Self = Self::new();
}
impl<T> Primal for Option<T> {
    const BLANK: Self = None;
}
impl<T> Primal for mem::MaybeUninit<T> {
    const BLANK: Self = Self::uninit();
}
impl<T: Primal, const N: usize> Primal for [T; N] {
    const BLANK: Self = [const { T::BLANK }; N];
}
impl<T: Primal, U: Primal> Primal for (T, U) {
    const BLANK: Self = (T::BLANK, U::BLANK);
}
