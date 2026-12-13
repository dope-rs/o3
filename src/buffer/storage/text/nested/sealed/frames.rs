use crate::{
    buffer::{
        self,
        storage::text::{packed, sealed::short},
    },
    depot::array::copy,
};
use std::{marker::PhantomData, str};

pub trait Grammar: Copy {
    const SHAPES: &'static [Shape; 256];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Shape {
    Empty = 0,
    One = 1,
    Two = 2,
    Four = 4,
    Eight = 8,
    Split,
    Bytes,
    Array,
    Table,
    Invalid,
}

#[derive(Clone, Copy, Debug)]
pub struct Span<G> {
    start: u32,
    end: u32,
    grammar: PhantomData<fn(G) -> G>,
}

impl<G> Default for Span<G> {
    fn default() -> Self {
        Self {
            start: 0,
            end: 0,
            grammar: PhantomData,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Read {
        start: usize,
        offset: usize,
        requested: usize,
        remaining: usize,
    },
    Span {
        start: usize,
        len: usize,
    },
    Key {
        offset: usize,
        error: packed::ShortError,
    },
    Tag {
        offset: usize,
        actual: u8,
    },
    Nodes,
    Depth,
}

fn take<'a>(
    rest: &mut &'a [u8],
    start: usize,
    offset: usize,
    count: usize,
) -> Result<&'a [u8], Error> {
    let (value, tail) = rest.split_at_checked(count).ok_or(Error::Read {
        start,
        offset,
        requested: count,
        remaining: rest.len(),
    })?;
    *rest = tail;
    Ok(value)
}

fn body<'a>(rest: &mut &'a [u8], start: usize) -> Result<&'a [u8], Error> {
    let (len, tail) = rest.split_first_chunk().ok_or(Error::Read {
        start,
        offset: 0,
        requested: size_of::<u32>(),
        remaining: rest.len(),
    })?;
    *rest = tail;
    take(
        rest,
        start,
        size_of::<u32>(),
        u32::from_be_bytes(*len) as usize,
    )
}

#[derive(Clone, Copy)]
struct Frame<'a> {
    rest: &'a [u8],
    end: u32,
    table: bool,
}

impl<'a> Frame<'a> {
    fn offset(&self) -> usize {
        self.end as usize - self.rest.len()
    }

    fn next<G: Grammar>(&mut self) -> Result<Option<Self>, Error> {
        if self.table {
            let offset = self.offset();
            let (_, tail) =
                short(self.rest, offset).map_err(|error| Error::Key { offset, error })?;
            self.rest = tail;
        }
        let offset = self.offset();
        let actual = take(&mut self.rest, offset, 0, 1)?[0];
        let shape = G::SHAPES[usize::from(actual)];
        let start = offset + 1;
        match shape {
            Shape::Invalid => return Err(Error::Tag { offset, actual }),
            Shape::Empty => {}
            Shape::One | Shape::Two | Shape::Four | Shape::Eight => {
                take(&mut self.rest, start, 0, shape as usize)?;
            }
            Shape::Split => {
                take(&mut self.rest, start, 0, 1)?;
                take(&mut self.rest, start + 1, 0, 4)?;
            }
            Shape::Bytes | Shape::Array | Shape::Table => {
                let rest = body(&mut self.rest, start)?;
                if shape != Shape::Bytes {
                    return Ok(Some(Self {
                        rest,
                        end: self.offset() as u32,
                        table: shape == Shape::Table,
                    }));
                }
            }
        }
        Ok(None)
    }
}

impl<const N: usize, G: Grammar> packed::Scan<'_, N, Span<G>> {
    pub fn try_table<const DEPTH: usize, const NODES: usize>(&mut self) -> Result<(), Error> {
        let start = self.offset();
        let mut tail = self.rest;
        let rest = body(&mut tail, start)?;
        let len = size_of::<u32>() + rest.len();
        let Ok(end) = u32::try_from(start + len) else {
            return Err(Error::Span { start, len });
        };
        let mut stack = copy::Vec::<_, DEPTH>::from_one(Frame {
            rest,
            end,
            table: true,
        });
        let mut count = 0;
        while let Some(frame) = stack.last_mut() {
            if frame.rest.is_empty() {
                let _ = stack.pop();
                continue;
            }
            let child = frame.next::<G>()?;
            if count == NODES {
                return Err(Error::Nodes);
            }
            count += 1;
            if let Some(child) = child {
                stack.vacancy().ok_or(Error::Depth)?.insert(child);
            }
        }
        *self.extra = Span {
            start: start as u32 + size_of::<u32>() as u32,
            end,
            grammar: PhantomData,
        };
        self.rest = tail;
        Ok(())
    }
}

#[derive(Clone, Copy, Debug)]
pub enum Value<'a, G> {
    Empty(u8),
    One(u8, u8),
    Two(u8, [u8; 2]),
    Four(u8, [u8; 4]),
    Eight(u8, [u8; 8]),
    Split(u8, u8, [u8; 4]),
    Bytes(u8, &'a [u8]),
    Array(u8, Cursor<'a, G, false>),
    Table(u8, Cursor<'a, G, true>),
}

#[derive(Clone, Copy, Debug)]
pub struct Cursor<'a, G, const TABLE: bool>(Body<'a, G>);

#[derive(Clone, Copy, Debug)]
struct Body<'a, G> {
    rest: &'a [u8],
    grammar: PhantomData<fn(G) -> G>,
}

impl<S: buffer::raw::Source, const N: usize, G: Grammar> packed::Records<S, N, Span<G>> {
    pub fn table(&self) -> Option<Cursor<'_, G, true>> {
        let Span { start, end, .. } = self.extra;
        if start == 0 {
            return None;
        }
        let rest = unsafe { self.as_slice().get_unchecked(start as usize..end as usize) };
        Some(Cursor(Body::new(rest)))
    }
}

impl<'a, G: Grammar> Body<'a, G> {
    fn new(rest: &'a [u8]) -> Self {
        Self {
            rest,
            grammar: PhantomData,
        }
    }

    fn take(&mut self, len: usize) -> &'a [u8] {
        let (value, tail) = unsafe { self.rest.split_at_unchecked(len) };
        self.rest = tail;
        value
    }

    fn fixed<const N: usize>(&mut self) -> [u8; N] {
        unsafe { self.take(N).as_ptr().cast::<[u8; N]>().read() }
    }

    fn body(&mut self) -> &'a [u8] {
        let len = u32::from_be_bytes(self.fixed());
        self.take(len as usize)
    }

    fn value(&mut self) -> Value<'a, G> {
        let [tag] = self.fixed();
        match G::SHAPES[usize::from(tag)] {
            Shape::Empty => Value::Empty(tag),
            Shape::One => Value::One(tag, self.fixed::<1>()[0]),
            Shape::Two => Value::Two(tag, self.fixed()),
            Shape::Four => Value::Four(tag, self.fixed()),
            Shape::Eight => Value::Eight(tag, self.fixed()),
            Shape::Split => Value::Split(tag, self.fixed::<1>()[0], self.fixed()),
            Shape::Bytes => Value::Bytes(tag, self.body()),
            Shape::Array => Value::Array(tag, Cursor(Self::new(self.body()))),
            Shape::Table => Value::Table(tag, Cursor(Self::new(self.body()))),
            Shape::Invalid => unreachable!("shape"),
        }
    }
}

impl<G, const TABLE: bool> Cursor<'_, G, TABLE> {
    pub fn is_empty(&self) -> bool {
        self.0.rest.is_empty()
    }
}

impl<'a, G: Grammar> Iterator for Cursor<'a, G, true> {
    type Item = (&'a str, Value<'a, G>);

    fn next(&mut self) -> Option<Self::Item> {
        if self.is_empty() {
            return None;
        }
        let [len] = self.0.fixed();
        let key = unsafe { str::from_utf8_unchecked(self.0.take(usize::from(len))) };
        Some((key, self.0.value()))
    }
}

impl<'a, G: Grammar> Iterator for Cursor<'a, G, false> {
    type Item = Value<'a, G>;

    fn next(&mut self) -> Option<Self::Item> {
        (!self.is_empty()).then(|| self.0.value())
    }
}
