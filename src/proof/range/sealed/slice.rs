use crate::proof::{outcome, range};
use std::marker;

/// `N` bytes at most
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct Slice<'a, const N: usize>(&'a [u8]);

impl<'a, const N: usize> Slice<'a, N> {
    pub const fn try_new(input: &'a [u8]) -> Result<Self, outcome::Dearth<usize, usize>> {
        if input.len() > N {
            Err(outcome::Dearth {
                need: input.len(),
                spare: N,
            })
        } else {
            Ok(Self(input))
        }
    }

    pub const fn prefix(input: &'a [u8]) -> Self {
        match input.split_at_checked(N) {
            Some((head, _)) => Self(head),
            None => Self(input),
        }
    }

    pub(crate) const fn text(input: &'a str) -> Self {
        let (head, _) = input.split_at(input.floor_char_boundary(N));
        Self(head.as_bytes())
    }

    pub const fn bytes(self) -> &'a [u8] {
        self.0
    }

    pub const fn count(&self) -> range::Fitted<usize, range::Degree<N>> {
        range::Fitted {
            value: self.0.len(),
            _clause: marker::PhantomData,
        }
    }

    pub(crate) const fn byte(&self) -> range::Fitted<u8, range::Degree<N>> {
        const { assert!(N <= u8::MAX as usize) }
        range::Fitted {
            value: self.0.len() as u8,
            _clause: marker::PhantomData,
        }
    }

    pub const fn widen<const M: usize>(self) -> Slice<'a, M> {
        const { assert!(N <= M) }
        Slice(self.0)
    }
}

impl Slice<'_, 16> {
    /// the text as one number, its first byte the lowest, `fill` in every place behind it
    ///
    /// ```
    /// use o3::proof::range::Slice;
    ///
    /// assert_eq!(Slice::<16>::prefix(b"ab").word(0), 0x6261);
    /// assert_eq!(Slice::<16>::prefix(b"ab").word(0xff) as u32, 0xffff_6261);
    /// ```
    #[inline(always)]
    pub fn word(self, fill: u8) -> u128 {
        let text = self.0;
        let bits = 8 * text.len() as u32;
        let blank = u64::from_le_bytes([fill; 8]);
        if let (Some(head), Some(last)) = (text.first_chunk(), text.last_chunk()) {
            let last = u64::from_le_bytes(*last).unbounded_shr(128 - bits);
            let high = last | blank.unbounded_shl(bits - 64);
            return u128::from(u64::from_le_bytes(*head)) | u128::from(high) << 64;
        }
        let low = if let (Some(head), Some(last)) = (text.first_chunk(), text.last_chunk()) {
            let last = u64::from(u32::from_le_bytes(*last)) << (bits - 32);
            u64::from(u32::from_le_bytes(*head)) | last
        } else if let (Some(head), Some(last)) = (text.first_chunk(), text.last_chunk()) {
            let last = u64::from(u16::from_le_bytes(*last)) << (bits - 16);
            u64::from(u16::from_le_bytes(*head)) | last
        } else {
            text.first().map_or(0, |byte| u64::from(*byte))
        };
        u128::from(low | blank << bits) | u128::from(blank) << 64
    }
}
