use std::str;

use crate::buffer::{
    bytes::bounded::{MAX, Value},
    storage::text::packed::Inline,
};

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
#[repr(transparent)]
pub struct Text<'a, const LIMIT: usize = MAX>(&'a str);

impl<'a, const LIMIT: usize> Text<'a, LIMIT> {
    pub const fn try_str(value: &'a str) -> Option<Self> {
        if value.len() <= LIMIT {
            Some(Self(value))
        } else {
            None
        }
    }

    pub const fn as_str(&self) -> &'a str {
        self.0
    }

    pub const fn widen<const MAX: usize>(self) -> Text<'a, MAX> {
        const { assert!(LIMIT <= MAX) }
        Text(self.0)
    }
}

impl<'a, const LIMIT: usize> TryFrom<Value<&'a [u8], LIMIT>> for Text<'a, LIMIT> {
    type Error = str::Utf8Error;

    fn try_from(bytes: Value<&'a [u8], LIMIT>) -> Result<Self, Self::Error> {
        Ok(Self(str::from_utf8(bytes.as_slice())?))
    }
}

impl<'a, const N: usize> From<&'a Inline<N>> for Text<'a, N> {
    fn from(value: &'a Inline<N>) -> Self {
        Self(value.as_str())
    }
}
