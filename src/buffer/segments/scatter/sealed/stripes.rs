use std::{num::NonZero, ops};

use crate::{
    base::Either,
    buffer::{
        self, Residency,
        hold::Charge,
        resident,
        segments::{self, assembly::total, scatter},
        storage,
        write::consume,
    },
    mem::Rejected,
};

#[derive(Debug)]
pub enum Backing<'d> {
    Owned(Vec<u8>),
    Compact(storage::Shared),
    Retained(storage::Shared<resident::State<'d>>),
}

impl AsRef<[u8]> for Backing<'_> {
    fn as_ref(&self) -> &[u8] {
        match self {
            Self::Owned(bytes) => bytes,
            Self::Compact(bytes) => bytes.as_ref(),
            Self::Retained(bytes) => bytes.as_ref(),
        }
    }
}

impl Residency for Backing<'_> {
    fn resident(&self) -> usize {
        match self {
            Self::Owned(bytes) => bytes.capacity(),
            Self::Compact(bytes) => bytes.resident(),
            Self::Retained(bytes) => bytes.resident(),
        }
    }
}

// SAFETY: each arm owns its visible range and shared access preserves its bytes.
unsafe impl buffer::raw::Source for Backing<'_> {}
unsafe impl buffer::raw::Source for &mut Backing<'_> {}

unsafe impl buffer::raw::Store for &mut Backing<'_> {
    fn restrict(input: buffer::raw::Input<&mut Self, ops::Range<usize>>) {
        use buffer::raw::{Input, Store};

        let (source, range) = input.into_parts();
        unsafe {
            match source {
                Backing::Owned(bytes) => Store::project(Input::from_parts(bytes, range)),
                Backing::Compact(bytes) => Store::project(Input::from_parts(bytes, range)),
                Backing::Retained(bytes) => Store::project(Input::from_parts(bytes, range)),
            }
        }
    }
}

/// Moving the owner leaves its immutable backing at the same address.
pub trait Stable: super::Sealed + buffer::raw::Source + Residency {}

impl super::Sealed for Backing<'_> {}
impl Stable for Backing<'_> {}
impl Stable for storage::Shared {}
impl Stable for storage::Shared<resident::State<'_>> {}

type Span<B> = Either<B, Option<NonZero<u8>>>;
type Inputs<B, const N: usize> = ([Span<B>; N], Box<[u8]>);

#[derive(Debug)]
pub struct Stripes<B, const N: usize> {
    owners: [Span<B>; N],
    bytes: Box<[u8]>,
    width: NonZero<usize>,
    len: usize,
    charge: Charge,
}

fn require(required: usize, room: usize) -> Result<(), segments::Error> {
    consume::Error::check(required, room).map_err(segments::Error::Boundary)
}

impl<B: Stable, const N: usize> Stripes<B, N> {
    /// A recovered span uses a one-based rank. Only padding may be absent.
    pub fn try_new(
        owners: [Span<B>; N],
        bytes: Box<[u8]>,
        width: NonZero<usize>,
        len: usize,
    ) -> Result<Self, Rejected<Inputs<B, N>, segments::Error>> {
        let charge = match Self::check(&owners, bytes.len(), width, len) {
            Ok(charge) => charge,
            Err(error) => return Err(Rejected::new((owners, bytes), error)),
        };
        Ok(Self {
            owners,
            bytes,
            width,
            len,
            charge,
        })
    }

    fn check(
        owners: &[Span<B>; N],
        bytes: usize,
        width: NonZero<usize>,
        mut left: usize,
    ) -> Result<Charge, segments::Error> {
        require(left.div_ceil(width.get()), N)?;
        let mut charge = Charge::from_commit(left, bytes, usize::from(bytes != 0));
        let ranks = bytes / width;
        for owner in owners {
            let need = left.min(width.get());
            match owner {
                Either::Left(data) => {
                    require(need, data.as_ref().len())?;
                    let added = data.resident();
                    if added == 0 {
                        charge.logical -= need;
                    } else {
                        charge.resident = total::Error::resident(charge.resident, added)?;
                        charge.owners += 1;
                    }
                }
                Either::Right(None) => require(need, 0)?,
                Either::Right(Some(rank)) => require(usize::from(rank.get()), ranks)?,
            }
            left -= need;
        }
        Ok(charge)
    }

    pub const fn len(&self) -> usize {
        self.len
    }

    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub const fn charge(&self) -> Charge {
        self.charge
    }

    pub fn cursor<const LIMIT: usize>(
        &self,
        offset: usize,
    ) -> Option<StripeCursor<'_, B, N, LIMIT>> {
        const { assert!(LIMIT > 0) };
        Some(StripeCursor {
            source: self,
            remaining: self.len.checked_sub(offset)?,
            index: offset / self.width,
            local: offset % self.width,
        })
    }

    pub fn into_parts(self) -> Inputs<B, N> {
        (self.owners, self.bytes)
    }
}

pub struct StripeCursor<'a, B, const N: usize, const LIMIT: usize> {
    source: &'a Stripes<B, N>,
    index: usize,
    local: usize,
    remaining: usize,
}

// SAFETY: admission covers the complete logical range. Every grant advances
// within its current immutable span and cannot reach padding.
unsafe impl<'a, B: Stable, const N: usize, const LIMIT: usize> buffer::raw::Scatter<'a>
    for StripeCursor<'a, B, N, LIMIT>
{
    fn remaining(&self) -> usize {
        self.remaining
    }

    fn advance<const MAX: usize>(
        step: scatter::raw::Step<'_, 'a, Self, MAX>,
    ) -> buffer::raw::Chunk<'a, MAX> {
        let (cursor, cap) = step.into_parts();
        let source = cursor.source;
        let width = source.width.get();
        let len = cap.get().min(LIMIT).min(width - cursor.local);
        // SAFETY: positive remaining bytes imply a live logical index below N.
        let (bytes, start) = match unsafe { source.owners.get_unchecked(cursor.index) } {
            Either::Left(data) => (data.as_ref(), cursor.local),
            Either::Right(Some(rank)) => {
                let offset = (usize::from(rank.get()) - 1) * width;
                (source.bytes.as_ref(), offset + cursor.local)
            }
            Either::Right(None) => unreachable!("padding"),
        };
        cursor.remaining -= len;
        cursor.local += len;
        if cursor.local == width {
            cursor.index += 1;
            cursor.local = 0;
        }
        // SAFETY: the logical suffix fits the received bytes or a complete
        // recovery rank. The span, grant and LIMIT all have positive lengths.
        unsafe { buffer::raw::Chunk::new(bytes.get_unchecked(start..start + len)) }
    }
}

const _: () = {
    assert!(size_of::<Backing<'static>>() == 4 * size_of::<usize>());
    assert!(
        size_of::<StripeCursor<'static, storage::Shared, 4, 65535>>() == 4 * size_of::<usize>()
    );
};
