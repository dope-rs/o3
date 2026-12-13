use crate::{
    buffer::{
        self, View, hold, resident,
        storage::{self, Shared, Str},
    },
    mem::{rc, slot},
};
use std::{mem::MaybeUninit, ops::ControlFlow, str};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Missing(usize),
    Trailing {
        offset: usize,
        actual: usize,
    },
    Terminator {
        kind: u8,
        offset: usize,
        actual: usize,
    },
    Utf8 {
        kind: u8,
        offset: usize,
        error: str::Utf8Error,
    },
    Duplicate(u8),
}

pub struct Scan<'a, S: ?Sized, const K: u8> {
    source: View<'a, S>,
    rest: &'a [u8],
    fixed: Option<&'a str>,
}

pub enum Step<'a, S: ?Sized, const K: u8> {
    Field(u8, &'a str, Scan<'a, S, K>),
    End(End<'a, S, K>),
}

pub struct End<'a, S: ?Sized, const K: u8> {
    source: View<'a, S>,
    fixed: &'a str,
}

impl<'a, S: ?Sized, const K: u8> Scan<'a, S, K> {
    pub fn new(source: View<'a, S>) -> Self {
        Self {
            source,
            rest: source.as_slice(),
            fixed: None,
        }
    }

    pub fn try_next(mut self) -> Result<Step<'a, S, K>, Error> {
        let len = self.source.len();
        loop {
            let (&kind, rest) = self.rest.split_first().ok_or(Error::Missing(len))?;
            let actual = rest.len();
            let offset = len - actual;
            if kind == 0 {
                if !rest.is_empty() {
                    return Err(Error::Trailing { offset, actual });
                }
                return Ok(Step::End(End {
                    source: self.source,
                    fixed: self.fixed.unwrap_or_default(),
                }));
            }
            let mut parts = rest.splitn(2, |byte| *byte == 0);
            let (value, tail) = parts.next().zip(parts.next()).ok_or(Error::Terminator {
                kind,
                offset,
                actual,
            })?;
            let value = Str::try_utf8(value).map_err(|(valid, error)| Error::Utf8 {
                kind,
                offset: offset + valid,
                error,
            })?;
            self.rest = tail;
            if kind != K {
                return Ok(Step::Field(kind, value, self));
            }
            if self.fixed.replace(value).is_some() {
                return Err(Error::Duplicate(kind));
            }
        }
    }
}

impl<'a, S: ?Sized, const K: u8> End<'a, S, K> {
    pub const fn fixed(&self) -> &'a str {
        self.fixed
    }

    pub fn try_bind<const N: usize>(self) -> Result<Record<View<'a, S>, K, N>, usize> {
        if self.fixed.len() != N {
            return Err(self.fixed.len());
        }
        Ok(Record(self.source))
    }
}

#[repr(transparent)]
pub struct Record<S, const K: u8, const N: usize>(S);

impl<S: AsRef<[u8]>, const K: u8, const N: usize> Record<S, K, N> {
    pub fn cursor(&self) -> Cursor<'_, K, N> {
        unsafe { Cursor::new(self.0.as_ref()) }
    }
}

impl<S: ?Sized, const K: u8, const N: usize> Record<View<'_, S>, K, N> {
    pub fn as_slice(&self) -> &[u8] {
        self.0.as_slice()
    }

    pub fn try_hold<'d>(
        self,
        budget: resident::Budget<'d, S::Payer>,
        policy: hold::Policy,
    ) -> Result<Record<Shared<resident::State<'d>>, K, N>, hold::Error>
    where
        S: hold::raw::Retain<'d>,
    {
        let mut out = MaybeUninit::uninit();
        let held = self
            .0
            .try_hold(budget, policy, slot::Vacant::new(&mut out))?;
        Ok(Record(held.into_inner()))
    }
}

impl<O: buffer::Residency, const K: u8, const N: usize> buffer::Residency
    for Record<Shared<O>, K, N>
{
    fn resident(&self) -> usize {
        self.0.resident()
    }
}

impl<const K: u8, const N: usize> Record<Shared<resident::State<'_>>, K, N> {
    pub fn try_clone(&self) -> Result<Self, rc::Error> {
        self.0.try_clone().map(Self)
    }

    pub fn try_own(self) -> Result<Record<Shared, K, N>, (Self, storage::AllocError)> {
        match Shared::try_from(self.0) {
            Ok(owned) => Ok(Record(owned)),
            Err(rejected) => {
                let (source, error) = rejected.into_parts();
                Err((Self(source), error))
            }
        }
    }
}

pub struct Cursor<'a, const K: u8, const N: usize, const VALUE: bool = false>(&'a [u8]);

pub struct Field<'a, const K: u8, const N: usize> {
    kind: u8,
    rest: &'a [u8],
}

impl<'a, const K: u8, const N: usize, const VALUE: bool> Cursor<'a, K, N, VALUE> {
    fn pop(self) -> (u8, &'a [u8]) {
        unsafe { (*self.0.as_ptr(), self.0.get_unchecked(1..)) }
    }
}

impl<'a, const K: u8, const N: usize> Cursor<'a, K, N> {
    pub(in crate::buffer) unsafe fn new(input: &'a [u8]) -> Self {
        Self(input)
    }

    pub fn split(self) -> Option<Field<'a, K, N>> {
        let (kind, rest) = self.pop();
        (kind != 0).then_some(Field { kind, rest })
    }
}

impl<'a, const K: u8, const N: usize> Field<'a, K, N> {
    pub const fn kind(&self) -> u8 {
        self.kind
    }

    pub fn bytes(self) -> Cursor<'a, K, N, true> {
        Cursor(self.rest)
    }

    pub fn text(self) -> (&'a str, Cursor<'a, K, N>) {
        unsafe {
            let value = if self.kind == K {
                self.rest.get_unchecked(..N)
            } else {
                std::ffi::CStr::from_ptr(self.rest.as_ptr().cast()).to_bytes()
            };
            (
                str::from_utf8_unchecked(value),
                Cursor(self.rest.get_unchecked(value.len() + 1..)),
            )
        }
    }
}

impl<'a, const K: u8, const N: usize> Cursor<'a, K, N, true> {
    pub fn take(self) -> ControlFlow<Cursor<'a, K, N>, (u8, Self)> {
        let (byte, rest) = self.pop();
        if byte == 0 {
            ControlFlow::Break(Cursor(rest))
        } else {
            ControlFlow::Continue((byte, Self(rest)))
        }
    }
}
