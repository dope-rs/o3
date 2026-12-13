use core::{num::NonZero, ops::Range, ptr, str};

use crate::buffer::pool::{self, owners, packed};

const JOINED: u32 = 1 << 31;
const MARKS: usize = 2 * size_of::<[u32; 2]>();

pub struct Cursor<const N: usize> {
    span: pool::Span,
    start: u32,
    end: u32,
    read: usize,
    written: usize,
}

pub struct Field<'a, const N: usize> {
    fold: &'a mut Cursor<N>,
    origin: usize,
    head: usize,
}

pub enum Capture {
    None,
    First,
    Second,
}

#[derive(Debug)]
pub enum Error {
    Name(usize),
    Length(usize),
    Offset,
}

pub struct Edit<'a, const N: usize>(Field<'a, N>);

pub struct Chain<'a, const N: usize> {
    edit: Edit<'a, N>,
    input: usize,
    out: usize,
}

pub struct Part<'a, const N: usize> {
    chain: Chain<'a, N>,
    next: usize,
    width: usize,
    len: usize,
}

pub struct Tail<'a, const N: usize>(Chain<'a, N>);

#[repr(transparent)]
#[derive(Debug)]
pub struct Records<const N: usize>(pool::Span<owners::Plain, pool::Owned, pool::Frozen>);

#[repr(transparent)]
#[derive(Debug)]
pub struct Text<const N: usize>(Records<N>);

impl<const N: usize> Cursor<N> {
    pub fn new(owner: packed::Records<pool::Span, N>) -> Self {
        const { assert!(N >= MARKS) };
        Self {
            span: owner.0,
            start: 0,
            end: N as u32,
            read: 0,
            written: 0,
        }
    }

    fn bytes(&self) -> &[u8] {
        unsafe { self.span.as_slice().get_unchecked(self.end as usize..) }
    }

    fn tail(&mut self) -> &mut [u8] {
        unsafe {
            self.span
                .as_mut_slice()
                .get_unchecked_mut(self.end as usize..)
        }
    }

    pub fn field(&mut self) -> Result<Option<Field<'_, N>>, Error> {
        let bytes = self.bytes();
        let mut cursor = packed::Iter::<0>(unsafe { bytes.get_unchecked(self.read..) });
        let Some(record) = cursor.next() else {
            return Ok(None);
        };
        let len = record.name.len();
        if len >= JOINED as usize {
            return Err(Error::Name(len));
        }
        let origin = self.read;
        self.read = bytes.len() - cursor.0.len();
        Ok(Some(Field {
            fold: self,
            origin,
            head: packed::LEN + len,
        }))
    }

    pub fn finish(mut self) -> Records<N> {
        self.span.len = self.end + self.written as u32;
        Records(self.span.freeze())
    }

    pub fn freeze(mut self) -> Text<N> {
        let marks = self.span.as_mut_slice().as_mut_ptr().cast::<[u32; 2]>();
        unsafe { marks.write_unaligned([self.start, self.end]) };
        Text(self.finish())
    }
}

impl<'a, const N: usize> Field<'a, N> {
    pub fn parts<const M: usize>(&mut self) -> (&mut [u8; M], &[u8], &[u8]) {
        const { assert!(M <= N - MARKS) };
        let value = self.origin + self.head;
        unsafe {
            let (prefix, bytes) = self
                .fold
                .span
                .as_mut_slice()
                .split_at_mut_unchecked(self.fold.end as usize);
            (
                &mut *prefix.as_mut_ptr().add(MARKS).cast(),
                bytes.get_unchecked(self.origin + packed::LEN..value),
                bytes.get_unchecked(value..self.fold.read),
            )
        }
    }

    pub fn start(&self) -> usize {
        self.fold.end as usize + self.fold.written + self.head
    }

    fn compact(&mut self, len: usize) {
        if self.origin != self.fold.written {
            let data = self.fold.tail().as_mut_ptr();
            unsafe { ptr::copy(data.add(self.origin), data.add(self.fold.written), len) };
        }
    }

    pub fn keep(mut self, capture: Capture) -> Result<(), Error> {
        let len = self.fold.read - self.origin;
        self.compact(len);
        let value = len - self.head;
        self.commit(value, capture)
    }

    pub fn edit(mut self) -> Edit<'a, N> {
        self.compact(self.head);
        Edit(self)
    }

    pub fn repair<const ESCAPE: u8>(
        mut self,
        decode: impl Fn(u8, u8) -> Option<u8>,
    ) -> Result<(), pool::RepairError> {
        self.compact(self.head);
        let fold = self.fold;
        let source = self.origin + self.head..fold.read;
        let written = fold.written;
        let bytes = fold.tail();
        let text =
            pool::Repair::try_new(bytes, source, written + self.head)?.decode::<ESCAPE>(decode);
        let word = bytes.as_mut_ptr().cast::<u32>();
        unsafe {
            word.byte_add(written + 4)
                .write_unaligned(text.len() as u32)
        };
        let base = fold.end;
        fold.start = base + text.start as u32;
        fold.end = base + text.end as u32;
        fold.read -= text.end;
        fold.written = 0;
        Ok(())
    }

    fn commit(self, len: usize, capture: Capture) -> Result<(), Error> {
        let index = match capture {
            Capture::None => {
                self.fold.written += self.head + len;
                return Ok(());
            }
            Capture::First => 0,
            Capture::Second => 1,
        };
        let start = self.start();
        if start == u32::MAX as usize {
            return Err(Error::Offset);
        }
        let marks = self
            .fold
            .span
            .as_mut_slice()
            .as_mut_ptr()
            .cast::<[u32; 2]>();
        unsafe {
            marks
                .add(index)
                .write_unaligned([start as u32, (start + len) as u32])
        };
        self.fold.written += self.head + len;
        Ok(())
    }
}

impl<'a, const N: usize> Edit<'a, N> {
    fn start(&self) -> usize {
        self.0.fold.written + self.0.head
    }

    fn input(&self) -> usize {
        self.0.origin - self.0.fold.written
    }

    fn window(&mut self) -> &mut [u8] {
        let start = self.start();
        let fold = &mut self.0.fold;
        let end = fold.read;
        unsafe { fold.tail().get_unchecked_mut(start..end) }
    }

    pub fn parts(&mut self) -> (&mut [u8], Range<usize>) {
        let input = self.input();
        let bytes = self.window();
        let end = bytes.len();
        (bytes, input..end)
    }

    pub fn join(self) -> Chain<'a, N> {
        Chain {
            input: self.input(),
            out: 0,
            edit: self,
        }
    }

    pub fn finish(self, len: usize, capture: Capture) -> Result<(), Error> {
        self.publish(len, capture, 0)
    }

    fn publish(self, len: usize, capture: Capture, tag: u32) -> Result<(), Error> {
        if len > self.0.fold.read - self.start() {
            return Err(Error::Length(len));
        }
        let name = (self.0.head - packed::LEN) as u32 | tag;
        let fold = &mut *self.0.fold;
        let data = fold.tail().as_mut_ptr();
        unsafe {
            data.add(fold.written)
                .cast::<[u32; 2]>()
                .write_unaligned([name, len as u32])
        };
        self.0.commit(len, capture)
    }
}

impl<'a, const N: usize> Chain<'a, N> {
    pub fn source(&self) -> &[u8] {
        let fold = &self.edit.0.fold;
        let offset = self.edit.start() + self.input;
        unsafe { fold.bytes().get_unchecked(offset..fold.read) }
    }

    pub fn part(self, input: NonZero<usize>, len: usize) -> Result<Part<'a, N>, Error> {
        if input.get() > self.source().len() {
            return Err(Error::Length(input.get()));
        }
        let next = self.input + input.get();
        let width = (usize::BITS - len.leading_zeros() + 1).div_ceil(7) as usize;
        if len.saturating_add(width) > next - self.out {
            return Err(Error::Length(len));
        }
        Ok(Part {
            chain: self,
            next,
            width,
            len,
        })
    }
}

impl<'a, const N: usize> Part<'a, N> {
    pub fn parts(&mut self) -> (&mut [u8], Range<usize>, usize) {
        let out = self.chain.out;
        let source = self.chain.input - out..self.next - out - 1;
        let bytes = self.chain.edit.window();
        (
            unsafe { bytes.get_unchecked_mut(out..self.next) },
            source,
            self.width,
        )
    }

    fn write(mut self, last: bool) -> Chain<'a, N> {
        let mut value = self.len << 1 | usize::from(last);
        let ptr = self.chain.edit.window().as_mut_ptr();
        let mut at = self.chain.out;
        loop {
            let byte = (value & 0x7f) as u8;
            value >>= 7;
            unsafe { ptr.add(at).write(byte | u8::from(value != 0) << 7) };
            at += 1;
            if value == 0 {
                break;
            }
        }
        self.chain.input = self.next;
        self.chain.out = at + self.len;
        self.chain
    }

    pub fn more(self) -> Chain<'a, N> {
        self.write(false)
    }

    pub fn tail(self) -> Tail<'a, N> {
        Tail(self.write(true))
    }
}

impl<const N: usize> Tail<'_, N> {
    pub fn parts(&mut self) -> (&mut [u8], Range<usize>) {
        let start = self.0.input - self.0.out;
        let bytes = unsafe { self.0.edit.window().get_unchecked_mut(self.0.out..) };
        let end = bytes.len();
        (bytes, start..end)
    }

    pub fn finish(self, len: usize) -> Result<(), Error> {
        self.0
            .edit
            .publish(self.0.out.saturating_add(len), Capture::None, JOINED)
    }
}

impl<const N: usize> Text<N> {
    pub fn records(&self) -> &Records<N> {
        &self.0
    }

    pub fn as_str(&self) -> Option<&str> {
        unsafe { Some(str::from_utf8_unchecked(self.0.present::<true>()?)) }
    }
}

impl<const N: usize> Records<N> {
    pub fn suffix<const M: usize>(&self) -> &[u8; M] {
        const { assert!(M <= N - MARKS) };
        unsafe { &*self.0.as_slice().as_ptr().add(MARKS).cast() }
    }

    fn marked<const FIRST: bool>(&self) -> (bool, &[u8]) {
        let bytes = self.0.as_slice();
        let marks = bytes.as_ptr().cast::<[u32; 2]>();
        let [start, end] = unsafe { marks.add(usize::from(!FIRST)).read_unaligned() };
        let value = unsafe { bytes.get_unchecked(start as usize..end as usize) };
        (start != 0, value)
    }

    pub fn present<const FIRST: bool>(&self) -> Option<&[u8]> {
        let (present, value) = self.marked::<FIRST>();
        present.then_some(value)
    }

    pub fn second(&self) -> &[u8] {
        self.marked::<false>().1
    }

    pub fn entries(owner: Option<&Self>) -> Iter<'_> {
        let bytes = match owner {
            Some(owner) => unsafe { owner.0.as_slice().get_unchecked(N..) },
            None => &[],
        };
        Iter {
            fields: packed::Iter(bytes),
            parts: None,
        }
    }
}

pub struct Iter<'a> {
    fields: packed::Iter<'a, JOINED>,
    parts: Option<packed::Record<'a>>,
}

impl<'a> Iterator for Iter<'a> {
    type Item = packed::Record<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        let part = match self.parts {
            Some(record) if record.tag => {
                self.parts = None;
                return Some(packed::Record {
                    tag: false,
                    ..record
                });
            }
            Some(ref mut part) => part,
            None => {
                let record = self.fields.next()?;
                if !record.tag {
                    return Some(record);
                }
                self.parts.insert(record)
            }
        };
        let mut bytes = part.value;
        let mut word = 0usize;
        let mut shift = 0;
        loop {
            let byte = unsafe { *bytes.get_unchecked(0) };
            bytes = unsafe { bytes.get_unchecked(1..) };
            word |= usize::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                break;
            }
            shift += 7;
        }
        let (value, rest) = unsafe { bytes.split_at_unchecked(word >> 1) };
        part.value = rest;
        part.tag = word & 1 != 0;
        Some(packed::Record {
            value,
            tag: false,
            ..*part
        })
    }
}

const _: () = {
    assert!(size_of::<Iter<'static>>() == 7 * size_of::<usize>());
    assert!(size_of::<Records<16>>() == size_of::<pool::Span>());
    assert!(size_of::<Option<Records<16>>>() == size_of::<pool::Span>());
    assert!(size_of::<Text<16>>() == size_of::<pool::Span>());
    assert!(size_of::<Option<Text<16>>>() == size_of::<pool::Span>());
};
