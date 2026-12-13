use core::{num::NonZero, ops::Range, ptr};

use crate::buffer::pool::{self, owners, packed, sealed::span::text};

const JOINED: u32 = 1 << 31;
const MARKS: usize = 2 * size_of::<[u32; 2]>();

pub struct Cursor<const N: usize> {
    draft: pool::Draft<N>,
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
pub struct Text<const N: usize>(pool::Text<N>);

impl<const N: usize> Cursor<N> {
    pub fn new(owner: packed::Records<pool::Span, N>) -> Self {
        const { assert!(N >= MARKS) };
        Self {
            draft: unsafe { pool::Draft::admitted(owner.0) },
            read: 0,
            written: 0,
        }
    }

    pub fn field(&mut self) -> Result<Option<Field<'_, N>>, Error> {
        let bytes = self.draft.bytes();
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

    pub fn finish(self) -> Records<N> {
        Records(self.draft.into_bytes(self.written))
    }

    pub fn freeze(self) -> Text<N> {
        Text(self.draft.freeze(self.written))
    }
}

impl<'a, const N: usize> Field<'a, N> {
    pub fn parts<const M: usize>(&mut self) -> (&mut [u8; M], &[u8], &[u8]) {
        const { assert!(M <= N - MARKS) };
        let (prefix, bytes) = self.fold.draft.parts();
        let value = self.origin + self.head;
        unsafe {
            (
                &mut *prefix.as_mut_ptr().add(MARKS).cast(),
                bytes.get_unchecked(self.origin + packed::LEN..value),
                bytes.get_unchecked(value..self.fold.read),
            )
        }
    }

    pub fn start(&self) -> usize {
        self.fold.draft.offset() + self.fold.written + self.head
    }

    fn compact(&mut self, len: usize) {
        if self.origin != self.fold.written {
            let data = self.fold.draft.parts().1.as_mut_ptr();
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
        let (text, before) = fold.draft.repair::<ESCAPE>(
            self.origin + self.head..fold.read,
            fold.written + self.head,
            decode,
        )?;
        let word = before.as_mut_ptr().cast::<u32>();
        unsafe {
            word.byte_add(fold.written + 4)
                .write_unaligned(text.len() as u32)
        };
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
        let marks = self.fold.draft.parts().0.as_mut_ptr().cast::<[u32; 2]>();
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
        unsafe { fold.draft.parts().1.get_unchecked_mut(start..fold.read) }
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
        let data = fold.draft.parts().1.as_mut_ptr();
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
        unsafe { fold.draft.bytes().get_unchecked(offset..fold.read) }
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
        unsafe { &*ptr::from_ref(self.0.owner()).cast() }
    }

    pub fn as_str(&self) -> Option<&str> {
        self.0.as_str()
    }
}

impl<const N: usize> Records<N> {
    pub fn suffix<const M: usize>(&self) -> &[u8; M] {
        const { assert!(M <= N - MARKS) };
        unsafe { &*self.0.as_slice().as_ptr().add(MARKS).cast() }
    }

    pub fn present<const FIRST: bool>(&self) -> Option<&[u8]> {
        unsafe { text::present::<FIRST>(&self.0) }
    }

    pub fn second(&self) -> &[u8] {
        unsafe { text::marked::<false>(&self.0).1 }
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
};
