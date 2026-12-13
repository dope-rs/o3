use std::{num::NonZero, ops::Range, str};

use crate::{
    buffer::{self, bytes::bounded::Text, resident, storage, write::consume},
    mem::rc,
};

#[derive(Debug)]
pub struct Record<'d, const N: usize> {
    bytes: resident::Exact<'d>,
    offsets: [u32; N],
}

#[derive(Debug)]
pub struct Capsule<'d> {
    bytes: resident::Exact<'d>,
    span: Range<u32>,
}

struct Source<'a, const N: usize> {
    fields: &'a [Text<'a, 255>; N],
    tail: &'a [u8],
}

impl<const N: usize> buffer::raw::Transfer for Source<'_, N> {
    unsafe fn copy_to(&self, mut target: *mut u8) {
        unsafe {
            for field in self.fields {
                let bytes = field.as_str().as_bytes();
                target.write(bytes.len() as u8);
                buffer::raw::Transfer::copy_to(bytes, target.add(1));
                target = target.add(1 + bytes.len());
            }
            buffer::raw::Transfer::copy_to(self.tail, target);
        }
    }
}

impl<'d, const N: usize> Record<'d, N> {
    pub fn try_copy(
        budget: resident::Budget<'d>,
        prefix: &[u8],
        fields: [Text<'_, 255>; N],
        tail: &[u8],
    ) -> Result<Self, resident::AllocError> {
        const { assert!(N > 0 && N <= 3) }
        let mut end = prefix.len();
        let mut offsets = [0; N];
        for (slot, field) in offsets.iter_mut().zip(&fields) {
            *slot = end as u32;
            end += 1 + field.as_str().len();
        }
        let total = consume::Error::checked_end(end, u32::MAX as usize, &[tail])
            .map_err(resident::AllocError::Capacity)?;
        let Some(capacity) = NonZero::new(total as u32) else {
            unreachable!("record")
        };
        let source = Source {
            fields: &fields,
            tail,
        };
        let input = unsafe { buffer::raw::Input::from_parts((prefix, source), capacity) };
        let bytes = resident::Exact::from_init(storage::raw::Init::try_copy(input, budget)?);
        Ok(Self { bytes, offsets })
    }

    pub fn as_slice(&self) -> &[u8] {
        self.bytes.as_ref()
    }

    pub const fn offsets(&self) -> &[u32; N] {
        &self.offsets
    }

    fn span(&self, index: usize) -> Range<u32> {
        let tag = self.offsets[index];
        let len = unsafe { *self.as_slice().get_unchecked(tag as usize) };
        let start = tag + 1;
        start..start + u32::from(len)
    }

    pub fn tail(&self) -> &[u8] {
        let end = self.span(N - 1).end;
        unsafe { self.as_slice().get_unchecked(end as usize..) }
    }

    pub fn field<const I: usize>(&self) -> Text<'_, 255> {
        const { assert!(I < N) }
        let value = unsafe { Capsule::text(&self.bytes, self.span(I)) };
        let Some(field) = Text::try_str(value) else {
            unreachable!("length")
        };
        field
    }

    pub fn try_field<const I: usize>(&self) -> Result<Capsule<'d>, rc::Error> {
        const { assert!(I < N) }
        Ok(Capsule {
            bytes: self.bytes.try_clone()?,
            span: self.span(I),
        })
    }
}

impl Capsule<'_> {
    unsafe fn text<'a>(bytes: &'a resident::Exact<'_>, span: Range<u32>) -> &'a str {
        let range = span.start as usize..span.end as usize;
        unsafe { str::from_utf8_unchecked(bytes.as_ref().get_unchecked(range)) }
    }

    pub fn as_str(&self) -> &str {
        unsafe { Self::text(&self.bytes, self.span.clone()) }
    }

    pub fn try_clone(&self) -> Result<Self, rc::Error> {
        Ok(Self {
            bytes: self.bytes.try_clone()?,
            span: self.span.clone(),
        })
    }
}

const _: () = {
    assert!(size_of::<Record<'_, 3>>() == 3 * size_of::<usize>());
    assert!(size_of::<Capsule<'_>>() == 2 * size_of::<usize>());
};
