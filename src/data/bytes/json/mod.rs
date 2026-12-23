use crate::{
    data::bytes::{self, scan, write},
    proof::region,
    store::{self, layout},
};

mod cause;
mod end;
mod escape;
mod fault;
mod quote;
mod text;
pub use cause::Cause;
pub use end::End;
pub use escape::Escape;
pub use fault::Fault;
pub use quote::Quote;
pub use text::Text;

/// how many lists and maps may lie in each other
pub const DEPTH: usize = u128::BITS as usize;

/// JSON as it was written: `new` has read it, or the author of its source vouches for it
///
/// ```compile_fail,E0277
/// let _ = o3::data::bytes::json::Raw::from("no JSON");
/// ```
#[derive(Clone, Copy)]
#[repr(transparent)]
pub struct Raw<T>(T, region::Inborn);

/// holds nothing but JSON, says the author of the type and nobody else
///
/// ```compile_fail,E0117
/// impl o3::data::bytes::json::Trusted for &str {
///     type Text = Self;
///
///     fn into_text(self) -> Self {
///         self
///     }
/// }
/// ```
pub trait Trusted {
    type Text;

    fn into_text(self) -> Self::Text;
}

impl<T> Raw<T> {
    pub fn into_inner(self) -> T {
        self.0
    }
}

impl<T: store::Steady + Copy> Raw<T> {
    pub fn new(value: T) -> Result<Self, Fault> {
        use crate::proof::range::Fitted;
        let text = bytes::text::Str::new(value)?;
        let text: &str = text.as_ref();
        let end = End::value(&mut scan::Ahead::from(text), 0, Fitted::FULL)?;
        end.over(text.as_bytes())?;
        Ok(Self(value, region::Inborn::NEW))
    }
}

impl<T: AsRef<[u8]>> AsRef<[u8]> for Raw<T> {
    fn as_ref(&self) -> &[u8] {
        self.0.as_ref()
    }
}

impl<S: Trusted> From<S> for Raw<S::Text> {
    #[inline(always)]
    fn from(source: S) -> Self {
        Self(source.into_text(), region::Inborn::NEW)
    }
}

/// what a pen gets of JSON that somebody keeps: its bytes, or the text that nobody has read yet
pub trait Lend {
    type Lent<'s>: write::Phrase
    where
        Self: 's;

    fn lend(&self) -> Self::Lent<'_>;
}

impl<T: store::Steady> Lend for Raw<T> {
    type Lent<'s>
        = &'s [u8]
    where
        T: 's;

    fn lend(&self) -> &[u8] {
        self.0.as_ref()
    }
}

impl<'a> Lend for Raw<write::Unread<'a>> {
    type Lent<'s>
        = write::Unread<'a>
    where
        'a: 's;

    fn lend(&self) -> write::Unread<'a> {
        self.0
    }
}

/// a list of JSON that holds nothing but strings
#[derive(Clone, Copy)]
pub struct Strings<T>(bytes::text::Str<T>, region::Inborn);

impl<T: store::Steady + Copy> Strings<T> {
    pub fn read(value: T) -> Result<Self, Fault> {
        let list = bytes::text::Str::new(value)?;
        let text: &str = list.as_ref();
        let end = End::strings(&mut scan::Ahead::from(text))?;
        end.over(text.as_bytes())?;
        Ok(Self(list, region::Inborn::NEW))
    }
}

impl<T: store::Steady> AsRef<str> for Strings<T> {
    fn as_ref(&self) -> &str {
        self.0.as_ref()
    }
}

impl<T: store::Steady + ?Sized> TryFrom<Strings<&T>> for Strings<Vec<u8>> {
    type Error = layout::Starved;

    fn try_from(list: Strings<&T>) -> Result<Self, Self::Error> {
        Ok(Self(list.0.copy()?, list.1))
    }
}

const _: () = {
    assert!(size_of::<Raw<&[u8]>>() == size_of::<&[u8]>());
    assert!(size_of::<Raw<Vec<u8>>>() == size_of::<Vec<u8>>());
    assert!(size_of::<Strings<&[u8]>>() == size_of::<&[u8]>());
};
