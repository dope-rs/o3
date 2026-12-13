use crate::buffer::storage::text::sealed::split_at;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Point<'a> {
    pub(super) text: &'a str,
    pub(super) index: u32,
}

impl<'a> Point<'a> {
    pub const fn try_new(text: &'a str, index: u32) -> Option<Self> {
        if text.is_char_boundary(index as usize) {
            Some(Self { text, index })
        } else {
            None
        }
    }

    pub const fn as_str(&self) -> &'a str {
        self.text
    }

    pub const fn index(self) -> u32 {
        self.index
    }

    pub fn split(self) -> (&'a str, &'a str) {
        unsafe { split_at(self.text, self.index as usize) }
    }

    pub fn before<const A: u8, const B: u8, const C: u8>(text: &'a str) -> (&'a str, &'a str) {
        const { assert!(A.is_ascii() && B.is_ascii() && C.is_ascii()) }
        match text.bytes().position(|b| b == A || b == B || b == C) {
            Some(at) => unsafe { split_at(text, at) },
            None => (text, ""),
        }
    }
}
