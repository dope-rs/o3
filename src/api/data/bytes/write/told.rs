use crate::{data::bytes::write, store};
use std::marker;

/// a constant that its type tells, for a `String` too if it is text
///
/// ```
/// use o3::data::bytes::write::{Fixed, Scribe as _, Tells, Told};
///
/// struct Word;
/// impl Tells<16> for Word {
///     const TEXT: Fixed<16> = Fixed::new(b"now");
/// }
/// let mut text = String::new();
/// let Ok(()) = text.put(Told::<Word, 16>::NEW);
/// assert_eq!(text, "now");
/// ```
///
/// ```compile_fail,E0080
/// use o3::data::bytes::write::{Fixed, Scribe as _, Tells, Told};
///
/// struct Word;
/// impl Tells<16> for Word {
///     const TEXT: Fixed<16> = Fixed::new(&[0xff]);
/// }
/// let _ = String::new().put(Told::<Word, 16>::NEW);
/// ```
#[derive(Debug)]
pub struct Told<T, const N: usize>(marker::PhantomData<fn() -> T>);

impl<T, const N: usize> Told<T, N> {
    pub const NEW: Self = Self(marker::PhantomData);
}

impl<T, const N: usize> Clone for Told<T, N> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T, const N: usize> Copy for Told<T, N> {}

impl<T: write::Tells<N>, const N: usize> write::Phrase for Told<T, N> {
    const TEXT: store::Sealed = {
        use std::str::from_utf8;
        store::Sealed(from_utf8(const { &T::TEXT }.as_bytes()).is_ok())
    };

    #[inline(always)]
    fn stream<W: write::Stream>(&self, out: &mut W) -> Result<(), W::Error> {
        out.fixed(const { &T::TEXT })
    }
}

const _: () = assert!(size_of::<Told<(), 16>>() == 0);
