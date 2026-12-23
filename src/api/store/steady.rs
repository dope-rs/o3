use crate::store;

/// bytes that stay the same between two calls, `TEXT` knows whether they are UTF-8
///
/// ```compile_fail,E0046
/// struct Mine(Vec<u8>);
/// impl AsRef<[u8]> for Mine {
///     fn as_ref(&self) -> &[u8] {
///         &self.0
///     }
/// }
/// impl o3::store::Steady for Mine {}
/// ```
pub trait Steady: AsRef<[u8]> {
    const TEXT: store::Sealed;
}

impl Steady for [u8] {
    const TEXT: store::Sealed = store::Sealed(false);
}
impl<const N: usize> Steady for [u8; N] {
    const TEXT: store::Sealed = store::Sealed(false);
}
impl Steady for Vec<u8> {
    const TEXT: store::Sealed = store::Sealed(false);
}
impl Steady for str {
    const TEXT: store::Sealed = store::Sealed(true);
}
impl Steady for String {
    const TEXT: store::Sealed = store::Sealed(true);
}
impl<B: Steady + ?Sized> Steady for &B {
    const TEXT: store::Sealed = B::TEXT;
}
