use std::{num::NonZero, ops, ptr, str};

use crate::{
    buffer,
    buffer::{bytes::bounded::Value, resident, storage, storage::inline::Bytes},
    mem::{Rejected, rc},
};

/// An immutable owner whose complete logical range is valid UTF-8.
#[derive(Debug, PartialEq, Eq, Hash)]
#[repr(transparent)]
pub struct Str<O: buffer::raw::Source = storage::Shared>(O);

impl<O: buffer::raw::Source> Str<O> {
    pub(in crate::buffer) unsafe fn new(owner: O) -> Self {
        Self(owner)
    }

    pub fn as_str(&self) -> &str {
        self
    }
}

impl<O: buffer::raw::Source> ops::Deref for Str<O> {
    type Target = str;

    fn deref(&self) -> &str {
        // SAFETY: Str admitted the unchanged source extent as UTF-8.
        unsafe { str::from_utf8_unchecked(self.0.as_ref()) }
    }
}

impl<'a> Str<&'a [u8]> {
    pub fn try_utf8(bytes: &'a [u8]) -> Result<&'a str, (usize, str::Utf8Error)> {
        const HIGH: u128 = u128::from_ne_bytes([0x80; 16]);
        let mut rest = bytes;
        loop {
            if let Some((chunk, tail)) = rest.split_first_chunk::<16>() {
                let Some(high) = NonZero::new(u128::from_le_bytes(*chunk) & HIGH) else {
                    rest = tail;
                    continue;
                };
                rest = rest.split_at(high.trailing_zeros() as usize / 8).1;
            } else if rest.is_empty()
                || bytes
                    .last_chunk::<16>()
                    .is_some_and(|last| u128::from_ne_bytes(*last) & HIGH == 0)
            {
                break;
            }
            if let Err(error) = str::from_utf8(rest) {
                return Err((bytes.len() - rest.len() + error.valid_up_to(), error));
            }
            break;
        }
        Ok(unsafe { str::from_utf8_unchecked(bytes) })
    }

    pub(in crate::buffer::storage) const fn is_allowed<const SET: u128>(byte: u8) -> bool {
        byte.is_ascii() && SET & (1 << byte) != 0
    }

    pub const fn try_ascii<const SET: u128>(bytes: &'a [u8]) -> Result<&'a str, (usize, u8)> {
        let mut index = 0;
        while index < bytes.len() {
            let byte = bytes[index];
            if !Self::is_allowed::<SET>(byte) {
                return Err((index, byte));
            }
            index += 1;
        }
        Ok(unsafe { str::from_utf8_unchecked(bytes) })
    }
}

impl Copy for Str<[u8; 1]> {}

impl<O: buffer::raw::Source + Copy> Clone for Str<O> {
    fn clone(&self) -> Self {
        Self(self.0)
    }
}

impl Str<[u8; 1]> {
    pub const fn try_table<const N: usize>(bytes: &[u8; N]) -> Option<&[Self; N]> {
        if bytes.is_ascii() {
            Some(unsafe { &*ptr::from_ref(bytes).cast() })
        } else {
            None
        }
    }

    pub fn join<const N: usize>(letters: &[Self; N]) -> &Str<[u8; N]> {
        unsafe { &*ptr::from_ref(letters).cast() }
    }
}

impl<'a, const CAP: usize> From<&'a Str<Bytes<CAP>>> for Value<&'a [u8], CAP> {
    fn from(value: &'a Str<Bytes<CAP>>) -> Self {
        Self::from(&value.0)
    }
}

impl<const CAP: usize, L: buffer::raw::Length> Str<Bytes<CAP, L>> {
    /// Retains the longest complete UTF-8 prefix that fits.
    pub fn prefix(value: &str) -> Self {
        let end = value.floor_char_boundary(CAP);
        // SAFETY: the boundary is within the source and at most CAP.
        let prefix = unsafe { value.as_bytes().get_unchecked(..end) };
        Self(Bytes::from(Value(prefix)))
    }
}

impl<const CAP: usize, L: buffer::raw::Length> Default for Str<Bytes<CAP, L>> {
    fn default() -> Self {
        Self(Bytes::new())
    }
}

impl From<Str<storage::Exact>> for Str<resident::Exact<'_>> {
    fn from(value: Str<storage::Exact>) -> Self {
        Self(resident::Exact::from_plain(value.0))
    }
}

impl Str<resident::Exact<'_>> {
    pub fn try_clone(&self) -> Result<Self, rc::Error> {
        self.0.try_clone().map(Self)
    }
}

impl Str {
    pub fn try_clone(&self) -> Result<Self, rc::Error> {
        self.0.try_clone().map(Self)
    }
}

impl<'d> Str<storage::Shared<resident::State<'d>>> {
    pub fn try_select(
        source: &storage::Shared<resident::State<'d>>,
        text: &str,
    ) -> Result<Option<Self>, rc::Error> {
        if text.is_empty() {
            return Ok(Some(Self(storage::Shared::new())));
        }
        let Some(view) = buffer::View::new(source).select(text.as_bytes()) else {
            return Ok(None);
        };
        Ok(Some(Self(view.try_clone()?)))
    }
}

impl<'d> TryFrom<Str<storage::Shared<resident::State<'d>>>> for Str {
    type Error = Rejected<Str<storage::Shared<resident::State<'d>>>, storage::AllocError>;

    fn try_from(text: Str<storage::Shared<resident::State<'d>>>) -> Result<Self, Self::Error> {
        storage::Shared::try_from(text.0)
            .map(Self)
            .map_err(|cause| {
                let (owner, error) = cause.into_parts();
                Rejected::new(Str(owner), error)
            })
    }
}

impl TryFrom<&mut String> for Str {
    type Error = crate::alloc::Exhausted;

    /// Transfers the text on success; allocation failure leaves it unchanged.
    fn try_from(value: &mut String) -> Result<Self, Self::Error> {
        if value.is_empty() {
            *value = String::new();
            return Ok(Self(storage::Shared::new()));
        }
        storage::raw::Tag::try_vec(value).map(Self)
    }
}

const _: () = {
    assert!(size_of::<Str>() == size_of::<storage::Shared>());
    assert!(size_of::<Result<Str, crate::alloc::Exhausted>>() == size_of::<Str>());
    assert!(size_of::<Str<resident::Exact<'static>>>() == size_of::<usize>());
};
