/// the high bits of so many bytes
static HIGH: [u128; 17] = {
    let mut high = [0; 17];
    let mut size = 1;
    while size < high.len() {
        high[size] = high[size - 1] << 8 | 128;
        size += 1;
    }
    high
};

/// some bytes of a message and what lies behind them, which may be looked at and has no say
///
/// ```
/// use o3::data::bytes::{owned::Str, text::Front};
///
/// let (name, rest) = Front::split(b"na\xc3\xafve\xff", 6).expect("six bytes");
/// assert_eq!(Str::front(name).map(Str::text), Ok("na\u{ef}ve"));
/// assert_eq!(rest, b"\xff");
/// ```
#[derive(Clone, Copy)]
pub struct Front<'a> {
    bytes: &'a [u8],
    whole: &'a [u8],
}

impl<'a> From<&'a [u8]> for Front<'a> {
    fn from(bytes: &'a [u8]) -> Self {
        Self {
            bytes,
            whole: bytes,
        }
    }
}

impl<'a> Front<'a> {
    pub const fn split(whole: &'a [u8], size: usize) -> Option<(Self, &'a [u8])> {
        match whole.split_at_checked(size) {
            Some((bytes, rest)) => Some((Self { bytes, whole }, rest)),
            None => None,
        }
    }

    pub const fn bytes(self) -> &'a [u8] {
        self.bytes
    }

    pub const fn pop(self) -> Option<(u8, Self)> {
        match (self.bytes, self.whole) {
            ([first, bytes @ ..], [_, whole @ ..]) => Some((*first, Self { bytes, whole })),
            _ => None,
        }
    }

    /// these bytes, and all that lies there from their first one on
    pub(in crate::data::bytes) const fn parts(self) -> (&'a [u8], &'a [u8]) {
        (self.bytes, self.whole)
    }

    /// two times sixteen at most, each a letter by itself
    pub(in crate::data::bytes) fn is_plain(self) -> bool {
        let Self { bytes, whole } = self;
        if bytes.len() > 32 {
            return false;
        }
        let (window, high) = if let Some(high) = HIGH.get(bytes.len())
            && let Some(window) = whole.first_chunk()
        {
            (u128::from_le_bytes(*window), *high)
        } else if let Some(first) = bytes.first_chunk()
            && let Some(last) = bytes.last_chunk()
        {
            let both = u128::from_le_bytes(*first) | u128::from_le_bytes(*last);
            (both, HIGH[16])
        } else {
            return false;
        };
        window & high == 0
    }
}
