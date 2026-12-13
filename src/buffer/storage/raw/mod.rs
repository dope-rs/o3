use crate::{
    buffer::storage::{Shared, range},
    depot::queue::indexed::fifo,
    mem::Rejected,
};
use std::{iter, ops, ptr, str};

mod extent;
mod names;
mod select;
mod tag;
mod tagged;

pub use extent::Extent;
pub(in crate::buffer) use extent::Prefix;
pub use names::Names;
pub use select::Select;
pub use tag::Tag;
pub(in crate::buffer) use tag::{Complete, Init};
pub use tagged::Tagged;

pub struct Refill<S>(S);

type Fields<'s, H> = fifo::raw::Chain<'s, H, u64>;
type Data<O> = (Shared<O>, bool, u32);
type Counted<'s, H, O> = fifo::raw::Chain<'s, H, u64, Data<O>>;
type Cursor<'a, 's, H, O> = fifo::raw::Cursor<'a, 's, H, u64, Data<O>, u32>;
type Error = (u32, Option<str::Utf8Error>);
type Failure<'s, H, O> = Rejected<(Fields<'s, H>, Shared<O>), Error>;

pub struct Pairs<T>(T);

fn bounds(span: u64) -> ops::Range<usize> {
    span as u32 as usize..(span >> 32) as usize
}

fn pair<H: Copy, P, S>(
    cursor: &mut fifo::raw::Cursor<'_, '_, H, u64, P, S>,
    first: u64,
    prefixed: bool,
) -> Option<(ops::Range<usize>, u64)> {
    let span = if prefixed { cursor.next()?.1 } else { first };
    Some((bounds(span), cursor.next()?.1))
}

fn validate<H: Copy>(fields: &Fields<'_, H>, source: &[u8], prefixed: bool) -> Result<u32, Error> {
    let mut cursor = fields.cursor();
    let mut index = 0;
    while let Some((_, first)) = cursor.next() {
        let (range, _) = pair(&mut cursor, first, prefixed).ok_or((index, None))?;
        let bytes = source.get(range).ok_or((index, None))?;
        if let Err(error) = str::from_utf8(bytes) {
            return Err((index, Some(error)));
        }
        index += 1;
    }
    Ok(index)
}

impl<'s, H: Copy, O> Pairs<Counted<'s, H, O>> {
    pub fn try_new(
        fields: Fields<'s, H>,
        source: Shared<O>,
        prefixed: bool,
    ) -> Result<Self, Failure<'s, H, O>> {
        match validate(&fields, source.as_ref(), prefixed) {
            Ok(count) => Ok(Self(fields.bind((source, prefixed, count)))),
            Err(error) => Err(Rejected::new((fields, source), error)),
        }
    }

    pub fn iter(&self) -> Pairs<Cursor<'_, 's, H, O>> {
        Pairs(self.0.cursor().with_state(self.0.payload().2))
    }
}

impl<'a, H: Copy, O> Iterator for Pairs<Cursor<'a, '_, H, O>> {
    type Item = (&'a str, u64);

    fn next(&mut self) -> Option<Self::Item> {
        let (source, prefixed, _) = self.0.payload();
        let (_, first) = self.0.next()?;
        let (range, value) = pair(&mut self.0, first, *prefixed)?;
        self.0.state -= 1;
        let text = unsafe { str::from_utf8_unchecked(source.as_ref().get_unchecked(range)) };
        Some((text, value))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let count = self.0.state as usize;
        (count, Some(count))
    }
}

impl<H: Copy, O> ExactSizeIterator for Pairs<Cursor<'_, '_, H, O>> {}
impl<H: Copy, O> iter::FusedIterator for Pairs<Cursor<'_, '_, H, O>> {}

type Tape<'s, H, O> =
    fifo::raw::Archive<fifo::raw::Chain<'s, H, u64, Shared<O>>, fifo::raw::Marks<2>>;
type Read<'a, 's, H, O> = fifo::raw::Cursor<'a, 's, H, u64, Shared<O>>;
type Pair<'a> = ([u64; 2], [&'a [u8]; 2]);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PairError {
    Missing,
    Field(range::Error),
    Value(range::Error),
}

pub struct Scan<'s, H, O>(Tape<'s, H, O>);

pub struct Following<'a, 's, H, O>(fifo::raw::Walk<'a, fifo::raw::Marks<2>, Read<'a, 's, H, O>>);

pub struct Step<'a, 's, H, O> {
    next: Following<'a, 's, H, O>,
    pair: Pair<'a>,
}

impl<'s, H: Copy, O> Scan<'s, H, O> {
    pub fn new(tape: Tape<'s, H, O>) -> Self {
        tape.section().at::<0>().borrow().save::<1>();
        Self(tape)
    }

    pub fn try_step(&mut self) -> Result<Option<Step<'_, 's, H, O>>, PairError> {
        let mut next = Following(self.0.section().at::<1>());
        Ok(next.try_next()?.map(|pair| Step { next, pair }))
    }

    pub fn into_inner(self) -> Tape<'s, H, O> {
        self.0
    }

    pub fn try_finish(self) -> Result<Pairs<Tape<'s, H, O>>, Self> {
        if self.0.section().resume::<1>().next().is_none() {
            Ok(Pairs(self.0))
        } else {
            Err(self)
        }
    }
}

impl<'a, H: Copy, O> Following<'a, '_, H, O> {
    pub fn try_next(&mut self) -> Result<Option<Pair<'a>>, PairError> {
        let mut walk = self.0.borrow();
        let Some((_, first)) = walk.shift() else {
            return Ok(None);
        };
        let second = walk.shift().ok_or(PairError::Missing)?.1;
        let spans = [first.get(), second.get()];
        let source = crate::buffer::View::new(walk.payload());
        let field = source.try_get(bounds(spans[0])).map_err(PairError::Field)?;
        let value = source.try_get(bounds(spans[1])).map_err(PairError::Value)?;
        Ok(Some((spans, [field.as_slice(), value.as_slice()])))
    }
}

impl<'a, 's, H, O> Step<'a, 's, H, O> {
    pub fn values(&self) -> [&'a [u8]; 2] {
        self.pair.1
    }

    pub fn spans(&self) -> [u64; 2] {
        self.pair.0
    }

    pub fn try_advance(mut self, text: &str) -> Result<(), Self> {
        if !ptr::eq(self.pair.1[1], text.as_bytes()) {
            return Err(self);
        }
        self.next.0.borrow().save::<1>();
        Ok(())
    }

    pub fn following(self) -> Following<'a, 's, H, O> {
        self.next
    }
}

impl<'s, H: Copy, O> Pairs<Tape<'s, H, O>> {
    pub fn iter(&self) -> Pairs<Read<'_, 's, H, O>> {
        Pairs(self.0.section().resume::<0>())
    }
}

impl<'a, H: Copy, O> Iterator for Pairs<Read<'a, '_, H, O>> {
    type Item = (&'a [u8], &'a str);

    fn next(&mut self) -> Option<Self::Item> {
        let (_, first) = self.0.next()?;
        let (field, value) = pair(&mut self.0, first, false)?;
        let source = self.0.payload().as_ref();
        unsafe {
            Some((
                source.get_unchecked(field),
                str::from_utf8_unchecked(source.get_unchecked(bounds(value))),
            ))
        }
    }
}

impl<H: Copy, O> iter::FusedIterator for Pairs<Read<'_, '_, H, O>> {}
