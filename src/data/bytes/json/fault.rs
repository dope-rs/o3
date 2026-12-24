use crate::data::bytes::json;

/// where a text stops being JSON, and why
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Fault {
    pub at: usize,
    pub cause: json::Cause,
}

impl From<std::str::Utf8Error> for Fault {
    fn from(bad: std::str::Utf8Error) -> Self {
        Self {
            at: bad.valid_up_to(),
            cause: json::Cause::Utf8,
        }
    }
}

impl Fault {
    pub(super) const fn new(text: &[u8], at: usize, cause: json::Cause) -> Self {
        let cause = if at < text.len() {
            cause
        } else {
            json::Cause::End
        };
        Self { at, cause }
    }

    /// a byte that cannot follow the one before it
    #[cold]
    pub fn odd(text: &[u8], at: usize) -> Self {
        let last = text.get(..at).and_then(<[u8]>::last);
        let cause = if last.is_some_and(u8::is_ascii_digit) {
            json::Cause::Number
        } else {
            json::Cause::Byte
        };
        Self::new(text, at, cause)
    }
}
