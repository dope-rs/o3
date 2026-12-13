use core::{ops::Range, ptr, str};

use crate::buffer::pool::{self, Span, owners};

type Frozen = Span<owners::Plain, pool::Owned, pool::Frozen>;

#[repr(transparent)]
#[derive(Debug)]
pub struct Text<const N: usize>(Frozen);

pub struct Draft<const N: usize> {
    span: Span,
    start: u32,
    end: u32,
}

#[derive(Debug)]
pub enum RepairError {
    Bounds {
        capacity: usize,
        source: Range<usize>,
        destination: usize,
    },
}

pub struct Repair<'a> {
    bytes: &'a mut [u8],
    read: usize,
    start: usize,
    written: usize,
}

impl<const N: usize> Draft<N> {
    pub fn try_new(span: Span) -> Result<Self, Span> {
        if span.len() < N {
            return Err(span);
        }
        Ok(unsafe { Self::admitted(span) })
    }

    pub(in crate::buffer) unsafe fn admitted(span: Span) -> Self {
        const { assert!(N >= 8) };
        Self {
            span,
            start: 0,
            end: N as u32,
        }
    }

    pub fn bytes(&self) -> &[u8] {
        unsafe { self.span.as_slice().get_unchecked(self.offset()..) }
    }

    pub const fn offset(&self) -> usize {
        self.end as usize
    }

    pub fn parts(&mut self) -> (&mut [u8; N], &mut [u8]) {
        let offset = self.offset();
        let bytes = self.span.as_mut_slice();
        unsafe {
            let (prefix, tail) = bytes.split_at_mut_unchecked(offset);
            (&mut *prefix.as_mut_ptr().cast(), tail)
        }
    }

    pub fn repair<const ESCAPE: u8>(
        &mut self,
        source: Range<usize>,
        dst: usize,
        decode: impl Fn(u8, u8) -> Option<u8>,
    ) -> Result<(Range<usize>, &mut [u8]), RepairError> {
        let base = self.offset();
        let bytes = unsafe { self.span.as_mut_slice().get_unchecked_mut(base..) };
        let range = Repair::try_new(bytes, source, dst)?.decode::<ESCAPE>(decode);
        self.start = (base + range.start) as u32;
        self.end = (base + range.end) as u32;
        let before = unsafe { bytes.get_unchecked_mut(..range.start) };
        Ok((range, before))
    }

    pub fn into_bytes(mut self, rest: usize) -> Frozen {
        self.span.truncate(self.offset().saturating_add(rest));
        self.span.freeze()
    }

    pub fn freeze(mut self, rest: usize) -> Text<N> {
        let prefix = self.span.as_mut_slice().as_mut_ptr().cast::<[u32; 2]>();
        unsafe { prefix.write_unaligned([self.start, self.end]) };
        Text(self.into_bytes(rest))
    }
}

pub(in crate::buffer::pool) unsafe fn marked<const FIRST: bool>(span: &Frozen) -> (bool, &[u8]) {
    let bytes = span.as_slice();
    let marks = bytes.as_ptr().cast::<[u32; 2]>();
    let [start, end] = unsafe { marks.add(usize::from(!FIRST)).read_unaligned() };
    let value = unsafe { bytes.get_unchecked(start as usize..end as usize) };
    (start != 0, value)
}

pub(in crate::buffer::pool) unsafe fn present<const FIRST: bool>(span: &Frozen) -> Option<&[u8]> {
    let (present, value) = unsafe { marked::<FIRST>(span) };
    present.then_some(value)
}

impl<const N: usize> Text<N> {
    pub const fn owner(&self) -> &Frozen {
        &self.0
    }

    pub fn into_bytes(self) -> Frozen {
        self.0
    }

    pub fn as_str(&self) -> Option<&str> {
        unsafe { Some(str::from_utf8_unchecked(present::<true>(&self.0)?)) }
    }
}

impl<const N: usize> AsRef<[u8]> for Text<N> {
    fn as_ref(&self) -> &[u8] {
        self.0.as_slice()
    }
}

unsafe impl<const N: usize> crate::buffer::raw::Source for Text<N> {}

impl<'a> Repair<'a> {
    pub fn try_new(
        bytes: &'a mut [u8],
        source: Range<usize>,
        dst: usize,
    ) -> Result<Self, RepairError> {
        let capacity = bytes.len();
        if let Some(read) = source.start.checked_sub(dst)
            && source.start <= source.end
            && let Some(bytes) = bytes.get_mut(dst..source.end)
        {
            Ok(Self {
                bytes,
                read,
                start: dst,
                written: 0,
            })
        } else {
            Err(RepairError::Bounds {
                capacity,
                source,
                destination: dst,
            })
        }
    }

    pub fn decode<const ESCAPE: u8>(
        mut self,
        decode: impl Fn(u8, u8) -> Option<u8>,
    ) -> Range<usize> {
        let mut next = None;
        loop {
            let byte = match next {
                Some(byte) => byte,
                None => {
                    self.literal::<ESCAPE>();
                    let Some(byte) = self.token::<ESCAPE>(&decode) else {
                        break;
                    };
                    byte
                }
            };
            next = self.scalar::<ESCAPE>(byte, &decode);
        }
        self.start..self.start + self.written
    }

    fn rest(&self) -> &[u8] {
        unsafe { self.bytes.get_unchecked(self.read..) }
    }

    fn literal<const ESCAPE: u8>(&mut self) {
        let rest = self.rest();
        let len = rest
            .iter()
            .position(|byte| *byte == ESCAPE || !byte.is_ascii())
            .unwrap_or(rest.len());
        if len != 0 && self.read != self.written {
            let ptr = self.bytes.as_mut_ptr();
            unsafe { ptr::copy(ptr.add(self.read), ptr.add(self.written), len) };
        }
        self.read += len;
        self.written += len;
    }

    fn token<const ESCAPE: u8>(&mut self, decode: &impl Fn(u8, u8) -> Option<u8>) -> Option<u8> {
        let (&byte, tail) = self.rest().split_first()?;
        if byte == ESCAPE
            && let [high, low, ..] = tail
            && let Some(decoded) = decode(*high, *low)
        {
            self.read += 3;
            Some(decoded)
        } else {
            self.read += 1;
            Some(byte)
        }
    }

    fn scalar<const ESCAPE: u8>(
        &mut self,
        first: u8,
        decode: &impl Fn(u8, u8) -> Option<u8>,
    ) -> Option<u8> {
        let width = match first {
            0x00..=0x7f => {
                self.write(&[first]);
                return None;
            }
            0xc2..=0xdf => 2,
            0xe0..=0xef => 3,
            0xf0..=0xf4 => 4,
            _ => {
                self.write(b"?");
                return None;
            }
        };
        let mut bytes = [first, 0, 0, 0];
        for (index, slot) in bytes[1..width].iter_mut().enumerate() {
            match self.token::<ESCAPE>(decode) {
                Some(byte @ 0x80..=0xbf) => *slot = byte,
                next => {
                    self.write(&b"????"[..1 + index]);
                    return next;
                }
            }
        }
        let out = match (first, bytes[1]) {
            (0xe0, 0x80..=0x9f)
            | (0xed, 0xa0..=0xbf)
            | (0xf0, 0x80..=0x8f)
            | (0xf4, 0x90..=0xbf) => b"????",
            _ => &bytes,
        };
        self.write(&out[..width]);
        None
    }

    fn write(&mut self, bytes: &[u8]) {
        unsafe {
            ptr::copy_nonoverlapping(
                bytes.as_ptr(),
                self.bytes.as_mut_ptr().add(self.written),
                bytes.len(),
            );
        }
        self.written += bytes.len();
    }
}

const _: () = {
    assert!(size_of::<Text<8>>() == size_of::<Span>());
    assert!(size_of::<Option<Text<8>>>() == size_of::<Span>());
};
