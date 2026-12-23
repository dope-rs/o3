use crate::{
    data::bytes::{scan, text},
    proof::outcome,
    store::{self, layout, vector, zero},
};
use std::{fmt, ptr};

/// bytes that are UTF-8, asked once
#[derive(Copy, Clone, PartialEq, Eq, Hash)]
#[repr(transparent)]
pub struct Str<B>(B);

impl<B: store::Steady> Str<B> {
    pub fn new(value: B) -> Result<Self, std::str::Utf8Error> {
        if !B::TEXT.0 {
            check(value.as_ref())?;
        }
        Ok(Self(value))
    }
}

impl<B: store::Steady + ?Sized> Str<&B> {
    pub(in crate::data::bytes) fn copy(self) -> Result<Str<Vec<u8>>, layout::Starved> {
        use crate::store::vector::Pile;
        Ok(Str(Pile::copy(self.0.as_ref())?))
    }
}

impl<B: store::Steady> store::Steady for Str<B> {
    const TEXT: store::Utf8 = store::Utf8(true);
}

impl<B: store::Steady> AsRef<[u8]> for Str<B> {
    fn as_ref(&self) -> &[u8] {
        self.0.as_ref()
    }
}

impl<B: store::Steady> AsRef<str> for Str<B> {
    fn as_ref(&self) -> &str {
        Str(self.0.as_ref()).text()
    }
}

impl<'a> From<&'a str> for Str<&'a [u8]> {
    fn from(text: &'a str) -> Self {
        Self(text.as_bytes())
    }
}

impl<'a> Str<&'a [u8]> {
    pub fn front(front: text::Front<'a>) -> Result<Self, std::str::Utf8Error> {
        let bytes = front.bytes();
        if front.is_plain() || Self::is_text(bytes) {
            Ok(Self(bytes))
        } else {
            Self::again(bytes)
        }
    }

    #[cold]
    fn is_text(bytes: &[u8]) -> bool {
        scan::is_utf8(bytes)
    }

    /// asks once more, for the place of the fault
    #[cold]
    fn again(bytes: &'a [u8]) -> Result<Self, std::str::Utf8Error> {
        Self::new(bytes)
    }

    pub(in crate::data::bytes) const fn plain<const SET: u128>(text: scan::Ascii<'a, SET>) -> Self {
        Self(text.bytes())
    }

    pub const fn text(self) -> &'a str {
        // SAFETY: complete Str byte sequence
        unsafe {
            use std::str::from_utf8_unchecked;
            from_utf8_unchecked(self.0)
        }
    }
}

impl<const N: usize> Str<[u8; N]> {
    /// `whole` is UTF-8
    pub(in crate::data::bytes) const unsafe fn joined(whole: [u8; N]) -> Self {
        Self(whole)
    }

    pub const fn literal(&self) -> &str {
        Str(self.0.as_slice()).text()
    }
}

impl<W: zero::Pod, const N: usize> Str<vector::Borne<u8, W, N, vector::Copied>> {
    pub fn prefix(value: &str) -> Self {
        use crate::proof::range::Slice;
        Self(Slice::<N>::text(value).into())
    }
}

impl<W: zero::Pod, const N: usize> fmt::Write for Str<vector::Borne<u8, W, N, vector::Copied>> {
    fn write_str(&mut self, value: &str) -> fmt::Result {
        use std::fmt::Error;
        self.0.append(value.as_bytes()).map_err(|_full| Error)
    }
}

impl Str<[u8; 1]> {
    pub const fn hex(byte: u8) -> [Self; 2] {
        use crate::proof::decimal::Printer;
        let [high, low] = Printer::hex(byte);
        [Self([high]), Self([low])]
    }

    pub const fn table<const N: usize>(bytes: &[u8; N]) -> Result<&[Self; N], outcome::Errant<u8>> {
        use crate::data::bytes::scan::ALL;
        if let Err((_, byte)) = scan::Ascii::<ALL>::parse(bytes) {
            return Err(outcome::Errant(byte));
        }
        // SAFETY: admitted Ascii array with transparent elements
        unsafe { Ok(&*ptr::from_ref(bytes).cast()) }
    }

    pub const fn join<const N: usize>(bytes: &[Self; N]) -> &str {
        // SAFETY: contiguous transparent elements each hold a complete character
        let text = unsafe { &*ptr::from_ref(bytes).cast::<[u8; N]>() };
        Str(text.as_slice()).text()
    }
}

#[inline]
fn check(text: &[u8]) -> Result<(), std::str::Utf8Error> {
    if scan::is_utf8(text) {
        Ok(())
    } else {
        refuse(text)
    }
}

#[cold]
fn refuse(text: &[u8]) -> Result<(), std::str::Utf8Error> {
    use std::str::from_utf8;
    from_utf8(text).map(drop)
}

const _: () = assert!(size_of::<Str<[u8; 1]>>() == 1);
