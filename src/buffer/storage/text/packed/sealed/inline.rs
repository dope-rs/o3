use std::str;

use crate::buffer::{bytes::bounded::Text, storage::inline::Prefix};

#[derive(Debug)]
#[repr(transparent)]
pub struct Inline<const N: usize>(Prefix<N>);

impl<const N: usize> Inline<N> {
    pub const EMPTY: Self = Self(Prefix::new());

    pub fn assign(&mut self, value: Text<'_, N>) {
        self.0.assign(value);
    }

    pub fn as_str(&self) -> &str {
        unsafe { str::from_utf8_unchecked(self.0.as_ref()) }
    }
}

const _: () = {
    assert!(size_of::<Inline<127>>() == 128);
    assert!(size_of::<Inline<255>>() == 256);
    assert!(align_of::<Inline<255>>() == 1);
};
