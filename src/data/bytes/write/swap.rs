use crate::{
    data::bytes::{scan, write},
    store,
};
use std::marker;

/// the words that stand for the bytes out of `SET`
pub trait Words<const SET: u128> {
    const LIST: &'static [(u8, &'static str)];
}

/// what each byte goes as: itself, or a word if it is out of `SET`; how long that is in the last place
#[derive(Debug)]
pub struct Table<const SET: u128>([[u8; 8]; 256]);

impl<const SET: u128> Table<SET> {
    const fn new(list: &[(u8, &str)]) -> Self {
        let mut words = [[0; 8]; 256];
        let mut rest = list;
        while let [(byte, text), tail @ ..] = rest {
            let [place @ .., count] = &mut words[*byte as usize];
            assert!(*count == 0, "a byte told twice");
            assert!(text.len() <= place.len(), "a word is seven bytes at most");
            place
                .split_at_mut(text.len())
                .0
                .copy_from_slice(text.as_bytes());
            *count = text.len() as u8;
            rest = tail;
        }
        Self::told(words)
    }

    /// from the words alone, the places of the others are empty
    pub(in crate::data::bytes) const fn told(mut words: [[u8; 8]; 256]) -> Self {
        let mut byte = 0;
        while byte < words.len() {
            let [letter, .., count] = &mut words[byte];
            if byte < 128 && SET >> byte & 1 == 0 {
                assert!(*count != 0, "a byte that goes without a word for it");
                assert!(*count > 1 && *count < 8, "a word has two to seven bytes");
            } else {
                assert!(*count == 0, "a word for a byte that stays");
                (*letter, *count) = (byte as u8, 1);
            }
            byte += 1;
        }
        Self(words)
    }

    #[inline(always)]
    pub(super) const fn word(&self, byte: u8) -> ([u8; 8], usize) {
        let word = self.0[byte as usize];
        (word, (u64::from_le_bytes(word) >> 56) as usize)
    }
}

impl Table<{ scan::ALL }> {
    /// for a text that goes as it stands
    pub(super) const NONE: &Self = &Self::told([[0; 8]; 256]);
}

/// letters whose bytes out of `SET` go as the words of a table
#[derive(Clone, Copy, Debug)]
pub struct Spelled<'a, const SET: u128>(pub &'a [u8], pub &'a Table<SET>);

impl<const SET: u128> Spelled<'_, SET> {
    /// piece by piece, for a stream that has no quicker way
    pub fn walk<O: write::Stream>(self, out: &mut O) -> Result<(), O::Error> {
        let Self(mut rest, table) = self;
        loop {
            use crate::data::bytes::scan::Class;
            let (clean, tail) = Class::<SET, false>::cut(rest);
            out.append(clean)?;
            let Some((byte, next)) = tail.split_first() else {
                return Ok(());
            };
            let (word, count) = table.word(*byte);
            out.append(&word[..count])?;
            rest = next;
        }
    }
}

impl<const SET: u128> write::Phrase for Spelled<'_, SET> {
    const TEXT: store::Utf8 = store::Utf8(false);

    #[inline(always)]
    fn stream<O: write::Stream>(&self, out: &mut O) -> Result<(), O::Error> {
        out.swap(*self)
    }
}

/// a text whose bytes out of `SET` go as the words of `W`
#[derive(Debug)]
pub struct Text<'a, W, const SET: u128>(&'a str, marker::PhantomData<W>);

impl<W, const SET: u128> Copy for Text<'_, W, SET> {}
impl<W, const SET: u128> Clone for Text<'_, W, SET> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<'a, W: Words<SET>, const SET: u128> Text<'a, W, SET> {
    pub const fn new(text: &'a str) -> Self {
        Self(text, marker::PhantomData)
    }
}

impl<W: Words<SET>, const SET: u128> write::Phrase for Text<'_, W, SET> {
    const TEXT: store::Utf8 = store::Utf8(true);

    #[inline(always)]
    fn stream<O: write::Stream>(&self, out: &mut O) -> Result<(), O::Error> {
        let table = const { &Table::<SET>::new(W::LIST) };
        out.swap(Spelled(self.0.as_bytes(), table))
    }
}

const _: () = assert!(size_of::<Text<'_, (), 0>>() == size_of::<&str>());
