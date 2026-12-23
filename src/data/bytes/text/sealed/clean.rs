use crate::{
    data::bytes::scan,
    proof::{self, outcome, range},
    store,
};
use std::{num, ops, ptr};

/// bytes without a zero
#[derive(Clone, Copy)]
pub struct Clean<B>(B);

/// a text cut at a separator, one field at each step
pub struct Fields<B> {
    source: B,
    start: usize,
    next: usize,
    sep: u8,
}

/// what a step came to: a field and more behind it, the last one, or a zero
pub enum Split<B> {
    More(Fields<B>),
    Last(Clean<B>, usize),
    Nul(usize),
}

/// 255 bytes at most, none of them zero
#[derive(Debug, Copy, Clone)]
pub struct Affix<'a>(range::Slice<'a, 255>);

impl<'a> From<&'a [num::NonZeroU8]> for Clean<&'a [u8]> {
    fn from(bytes: &'a [num::NonZeroU8]) -> Self {
        // SAFETY: identical nonzero byte layout
        let bytes = unsafe { &*(ptr::from_ref(bytes) as *const [u8]) };
        Self(bytes)
    }
}

impl<B: store::Steady> Fields<B> {
    pub fn head(&self) -> (Clean<&[u8]>, usize) {
        // SAFETY: `walk` leaves both ends inside the source, in this order
        let field = unsafe { self.source.as_ref().get_unchecked(self.start..self.next) };
        let head = match field.split_last() {
            Some((_, head)) => head,
            None => field,
        };
        (Clean(head), self.start)
    }

    pub fn step(mut self) -> Split<B> {
        let end = self.walk(0);
        self.finish(end)
    }

    pub fn until(mut self, stop: u8) -> ops::ControlFlow<usize, Split<B>> {
        let end = self.walk(stop);
        if end == Some(stop) {
            ops::ControlFlow::Break(self.next - 1)
        } else {
            ops::ControlFlow::Continue(self.finish(end))
        }
    }

    fn walk(&mut self, stop: u8) -> Option<u8> {
        self.start = self.next;
        for (i, &byte) in self.source.as_ref()[self.start..].iter().enumerate() {
            if byte == 0 || byte == self.sep || byte == stop {
                self.next = self.start + i + 1;
                return Some(byte);
            }
        }
        None
    }

    fn finish(self, end: Option<u8>) -> Split<B> {
        match end {
            Some(0) => Split::Nul(self.next - 1),
            Some(_) => Split::More(self),
            None => Split::Last(Clean(self.source), self.start),
        }
    }
}

impl<B: store::Steady> Clean<B> {
    pub fn scan(source: B, sep: u8) -> Fields<B> {
        Fields {
            source,
            start: 0,
            next: 0,
            sep,
        }
    }

    pub fn take(value: &mut B) -> Result<Self, usize>
    where
        B: proof::Primal,
    {
        use std::mem::replace;
        Clean::read(value.as_ref())?;
        Ok(Self(replace(value, B::BLANK)))
    }

    pub fn view(&self) -> Clean<&[u8]> {
        Clean(self.0.as_ref())
    }
}

impl<'a> Clean<&'a [u8]> {
    pub const fn apart(bytes: &'a [u8], sep: u8) -> Result<Self, outcome::Diverge<usize, usize>> {
        let mut tail = bytes;
        while let [byte, rest @ ..] = tail {
            let at = bytes.len() - tail.len();
            if *byte == 0 {
                return Err(outcome::Diverge::Lesser(at));
            }
            if *byte == sep {
                return Err(outcome::Diverge::Above(at));
            }
            tail = rest;
        }
        Ok(Self(bytes))
    }

    pub const fn read(bytes: &'a [u8]) -> Result<Self, usize> {
        match Self::apart(bytes, 0) {
            Ok(clean) => Ok(clean),
            Err(outcome::Diverge::Lesser(at) | outcome::Diverge::Above(at)) => Err(at),
        }
    }

    pub const fn bytes(self) -> &'a [u8] {
        self.0
    }

    pub const fn part(self) -> &'a [num::NonZeroU8] {
        // SAFETY: Clean excludes zero with identical NonZeroU8 layout
        unsafe { &*(ptr::from_ref(self.0) as *const [num::NonZeroU8]) }
    }

    pub const fn short(self) -> Result<Affix<'a>, outcome::Dearth<usize, usize>> {
        match range::Slice::try_new(self.0) {
            Ok(slice) => Ok(Affix(slice)),
            Err(short) => Err(short),
        }
    }
}

impl<'a, const SET: u128, const N: usize> From<&'a [scan::Class<SET, true>; N]> for Affix<'a> {
    fn from(value: &'a [scan::Class<SET, true>; N]) -> Self {
        use crate::data::bytes::scan::Ascii;
        const { assert!(SET & 1 == 0 && N <= 255) }
        Self(range::Slice::prefix(Ascii::from(value.as_slice()).bytes()))
    }
}

impl<'a> Affix<'a> {
    pub const fn width(self) -> Option<num::NonZeroU8> {
        num::NonZeroU8::new(self.0.byte().get())
    }

    pub const fn bytes(self) -> &'a [u8] {
        self.0.bytes()
    }
}

const _: () = {
    assert!(size_of::<Clean<String>>() == size_of::<String>());
    assert!(size_of::<Affix<'_>>() == size_of::<&[u8]>());
};
