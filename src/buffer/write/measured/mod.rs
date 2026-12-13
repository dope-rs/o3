use core::{fmt::NumBuffer, marker::PhantomData};

use crate::buffer::write::{self, Sink as _};

mod parts;
mod sealed;
pub(super) use parts::Parts;
pub use sealed::{bound::Bound, plan::Plan};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Overflow {
    pub left: usize,
    pub right: usize,
}

impl Overflow {
    fn add(left: usize, right: usize) -> Result<usize, Self> {
        left.checked_add(right).ok_or(Self { left, right })
    }
}

pub trait Literal {
    const BYTES: &'static [u8];
}

pub struct Fixed<T>(PhantomData<fn() -> T>);

impl<T: Literal> Fixed<T> {
    pub const VALUE: Self = Self(PhantomData);
}

pub trait Format {
    const PREFIX: u8;
    const END: [u8; 2];
}

pub struct Fields<F, I>(pub I, PhantomData<fn() -> F>);

impl<F: Format, I> Fields<F, I> {
    pub fn new(input: I) -> Self {
        Self(input, PhantomData)
    }
}

pub struct Group<I>(pub I);

pub trait Source: Parts {
    fn try_add(&self, start: usize) -> Result<usize, Overflow> {
        self.dynamic(Overflow::add(start, Self::FIXED)?)
    }
}

impl<I: Parts> Source for I {}

impl<T: Literal> Parts for Fixed<T> {
    const FIXED: usize = T::BYTES.len();

    fn emit<'a>(&self, mut out: write::raw::Cursor<'a>) -> write::raw::Cursor<'a> {
        let Ok(()) = out.write_slice(T::BYTES);
        out
    }
}

impl<T: Source> Parts for Group<T> {
    fn dynamic(&self, start: usize) -> Result<usize, Overflow> {
        self.0.try_add(start)
    }

    fn emit<'a>(&self, out: write::raw::Cursor<'a>) -> write::raw::Cursor<'a> {
        self.0.emit(out)
    }
}

fn field(start: usize, width: usize, bytes: usize) -> Result<usize, Overflow> {
    if let Some(added) = (width + bytes).checked_add(5)
        && let Some(total) = start.checked_add(added)
    {
        return Ok(total);
    }
    Overflow::add(Overflow::add(Overflow::add(start, 5)?, width)?, bytes)
}

fn bulk(start: usize, value: &[u8]) -> Result<usize, Overflow> {
    field(start, (value.len() | 1).ilog10() as usize + 1, value.len())
}

fn emit_field<F: Format>(out: &mut write::raw::Cursor<'_>, digits: &[u8], value: &[u8]) {
    let [a, b] = F::END;
    let Ok(()) = if let &[digit] = digits {
        out.write_slices([&[F::PREFIX, digit, a, b], value, &F::END])
    } else {
        out.write_slices([&[F::PREFIX], digits, &F::END, value, &F::END])
    };
}

fn emit_bulk<F: Format>(out: &mut write::raw::Cursor<'_>, value: &[u8]) {
    let mut scratch = NumBuffer::new();
    emit_field::<F>(out, value.len().format_into(&mut scratch).as_bytes(), value);
}

impl<F: Format> Parts for Fields<F, (&[u8], &[u8])> {
    fn dynamic(&self, start: usize) -> Result<usize, Overflow> {
        let (digits, value) = self.0;
        field(start, digits.len(), value.len())
    }

    fn emit<'a>(&self, mut out: write::raw::Cursor<'a>) -> write::raw::Cursor<'a> {
        let (digits, value) = self.0;
        emit_field::<F>(&mut out, digits, value);
        out
    }
}

impl<F: Format> Parts for Fields<F, &[&[u8]]> {
    fn dynamic(&self, start: usize) -> Result<usize, Overflow> {
        self.0.iter().copied().try_fold(start, bulk)
    }

    fn emit<'a>(&self, mut out: write::raw::Cursor<'a>) -> write::raw::Cursor<'a> {
        for value in self.0 {
            emit_bulk::<F>(&mut out, value);
        }
        out
    }
}

impl<F: Format> Parts for Fields<F, &[(&[u8], &[u8])]> {
    fn dynamic(&self, mut start: usize) -> Result<usize, Overflow> {
        for &(key, value) in self.0 {
            start = bulk(bulk(start, key)?, value)?;
        }
        Ok(start)
    }

    fn emit<'a>(&self, mut out: write::raw::Cursor<'a>) -> write::raw::Cursor<'a> {
        for &(key, value) in self.0 {
            emit_bulk::<F>(&mut out, key);
            emit_bulk::<F>(&mut out, value);
        }
        out
    }
}
