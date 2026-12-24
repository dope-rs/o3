use crate::data::bytes::scan;

/// bytes that all lie in `SET`
#[derive(Debug, Eq, PartialEq)]
pub struct Ascii<'a, const SET: u128>(pub(super) &'a [u8]);

impl<'a, const SET: u128> Ascii<'a, SET> {
    pub const fn parse(input: &'a [u8]) -> Result<Self, (usize, u8)> {
        let mut rest = input;
        while let [byte, tail @ ..] = rest {
            use crate::proof::outcome::Errant;
            if let Err(Errant(bad)) = scan::Class::<SET, true>::parse(*byte) {
                return Err((input.len() - rest.len(), bad));
            }
            rest = tail;
        }
        Ok(Self(input))
    }

    #[inline(always)]
    pub fn cut(input: &'a [u8]) -> (Self, &'a [u8]) {
        let (head, tail) = scan::Class::<SET, true>::cut(input);
        (Self(head), tail)
    }

    pub(in crate::data::bytes) const fn bytes(self) -> &'a [u8] {
        self.0
    }

    pub const fn as_str(&self) -> &'a str {
        use crate::data::bytes::text::Str;
        Str::plain(Self(self.0)).text()
    }
}

impl<'a, const SET: u128> From<&'a [scan::Class<SET, true>]> for Ascii<'a, SET> {
    fn from(row: &'a [scan::Class<SET, true>]) -> Self {
        // SAFETY: a strict class is one byte, transparent and ascii
        Self(unsafe {
            use std::ptr::from_ref;
            &*(from_ref(row) as *const [u8])
        })
    }
}

const _: () = assert!(size_of::<Ascii<'_, { scan::ALL }>>() == size_of::<&[u8]>());
