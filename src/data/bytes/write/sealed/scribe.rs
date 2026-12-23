use crate::{
    data::bytes::write::{self, sealed::pens::pane},
    proof::outcome,
};
use std::convert;

/// where phrases are put: a [`write::Window`], a `Vec`, a `String`
pub trait Scribe {
    type Error;
    fn put<S: write::Phrase>(&mut self, source: S) -> Result<(), Self::Error>;
}

impl Scribe for write::Window<'_> {
    type Error = outcome::Dearth<usize, usize>;

    #[inline(always)]
    fn put<S: write::Phrase>(&mut self, source: S) -> Result<(), Self::Error> {
        use crate::data::bytes::write::sealed::pens::most::Most;
        match pane::Pane::from(&mut *self.rest).write(&source) {
            Ok(wrote) => {
                self.pass(wrote);
                Ok(())
            }
            Err(short) if Most::of(&source).is_exact => Err(short),
            Err(_short) => {
                use std::mem::take;
                let (rest, end) = late(take(&mut self.rest), source);
                self.rest = rest;
                end
            }
        }
    }
}

/// piece by piece, where the room that an ink wants is not there
#[cold]
#[inline(never)]
fn late<S: write::Phrase>(
    rest: &mut [u8],
    source: S,
) -> (&mut [u8], Result<(), outcome::Dearth<usize, usize>>) {
    match pane::Pane::from(&mut *rest).exact(&source) {
        Ok(count) => (&mut rest[count..], Ok(())),
        Err(short) => (rest, Err(short)),
    }
}

impl Scribe for Vec<u8> {
    type Error = convert::Infallible;

    #[inline(always)]
    fn put<S: write::Phrase>(&mut self, source: S) -> Result<(), Self::Error> {
        match pane::Pane::from(self.spare_capacity_mut()).write(&source) {
            // SAFETY: the pane wrote so many bytes right behind the length
            Ok(wrote) => unsafe { self.set_len(self.len() + wrote.count()) },
            Err(_short) => pieces(self, source),
        }
        Ok(())
    }
}

/// piece by piece into a room that need be no larger than they are
#[cold]
#[inline(never)]
fn pieces<S: write::Phrase>(text: &mut Vec<u8>, source: S) {
    use crate::data::bytes::write::sealed::pens::count::Count;
    text.reserve(Count::<true>::of(&source));
    let Ok(()) = source.stream(text);
}

impl Scribe for String {
    type Error = convert::Infallible;

    fn put<S: write::Phrase>(&mut self, source: S) -> Result<(), Self::Error> {
        const { assert!(S::TEXT.0, "bytes that are no text, for a string") }
        // SAFETY: text goes behind text
        unsafe { self.as_mut_vec() }.put(source)
    }
}
