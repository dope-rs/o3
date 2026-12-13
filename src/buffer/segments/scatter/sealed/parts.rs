use crate::{
    base::Either,
    buffer::{
        self, Residency as _, hold, resident,
        segments::scatter,
        storage::{self, inline},
    },
};

pub struct ChargedParts<'d, const P: usize, const N: usize, const E: usize> {
    source: Either<Parts<'d, P, N>, [u8; E]>,
    charge: hold::Charge,
}

impl<'d, const P: usize, const N: usize, const E: usize> From<Parts<'d, P, N>>
    for ChargedParts<'d, P, N, E>
{
    fn from(parts: Parts<'d, P, N>) -> Self {
        let resident = parts.body.resident();
        let charge = hold::Charge::from_commit(
            parts.prefix.len() + parts.body.len().get() + N,
            P + resident + N,
            1 + usize::from(P != 0) + usize::from(resident != 0),
        );
        Self {
            source: Either::Left(parts),
            charge,
        }
    }
}

impl<const P: usize, const N: usize, const E: usize> From<[u8; E]> for ChargedParts<'_, P, N, E> {
    fn from(bytes: [u8; E]) -> Self {
        Self {
            source: Either::Right(bytes),
            charge: hold::Charge::from_owner(E, E),
        }
    }
}

impl<'d, const P: usize, const N: usize, const E: usize> ChargedParts<'d, P, N, E> {
    pub const fn charge(&self) -> hold::Charge {
        self.charge
    }

    pub fn cursor(&self, offset: usize) -> Option<PartsCursor<'_, 'd, P, N>> {
        match &self.source {
            Either::Left(parts) => parts.cursor(offset),
            Either::Right(bytes) => bytes.get(offset..).map(PartsCursor::single),
        }
    }
}

pub struct Parts<'d, const P: usize, const N: usize> {
    prefix: inline::Bytes<P>,
    body: storage::NonEmpty<storage::Shared<resident::State<'d>>>,
    suffix: [u8; N],
}

impl<'d, const P: usize, const N: usize> Parts<'d, P, N> {
    pub fn new(
        prefix: inline::Bytes<P>,
        body: storage::NonEmpty<storage::Shared<resident::State<'d>>>,
        suffix: [u8; N],
    ) -> Self {
        const {
            let room = usize::MAX - isize::MAX as usize;
            assert!(N != 0 && N <= room && P <= room - N);
            assert!(size_of::<PartsCursor<'_, '_, P, N>>() == 4 * size_of::<usize>());
        }
        Self {
            prefix,
            body,
            suffix,
        }
    }

    pub fn cursor(&self, offset: usize) -> Option<PartsCursor<'_, 'd, P, N>> {
        let prefix = self.prefix.as_ref();
        if offset < prefix.len() {
            return Some(PartsCursor {
                bytes: &prefix[offset..],
                next: Next::Body(self),
            });
        }
        let offset = offset - prefix.len();
        let body = self.body.as_ref();
        if offset < body.len() {
            return Some(PartsCursor {
                bytes: &body[offset..],
                next: Next::Suffix(&self.suffix),
            });
        }
        Some(PartsCursor::single(self.suffix.get(offset - body.len()..)?))
    }
}

enum Next<'a, 'd, const P: usize, const N: usize> {
    Body(&'a Parts<'d, P, N>),
    Suffix(&'a [u8; N]),
    End,
}

pub struct PartsCursor<'a, 'd, const P: usize, const N: usize> {
    bytes: &'a [u8],
    next: Next<'a, 'd, P, N>,
}

impl<'a, const P: usize, const N: usize> PartsCursor<'a, '_, P, N> {
    pub const fn single(bytes: &'a [u8]) -> Self {
        Self {
            bytes,
            next: Next::End,
        }
    }
}

// SAFETY: the current span is positive until exhaustion. Both successors borrow
// the same immutable owner and its admitted total fits usize.
unsafe impl<'a, const P: usize, const N: usize> buffer::raw::Scatter<'a>
    for PartsCursor<'a, '_, P, N>
{
    fn remaining(&self) -> usize {
        self.bytes.len()
            + match self.next {
                Next::Body(parts) => parts.body.len().get() + N,
                Next::Suffix(_) => N,
                Next::End => 0,
            }
    }

    fn advance<const MAX: usize>(
        step: scatter::raw::Step<'_, 'a, Self, MAX>,
    ) -> buffer::raw::Chunk<'a, MAX> {
        let (cursor, cap) = step.into_parts();
        let (bytes, rest) = cursor.bytes.split_at(cursor.bytes.len().min(cap.get()));
        cursor.bytes = if rest.is_empty() {
            match cursor.next {
                Next::Body(parts) => {
                    cursor.next = Next::Suffix(&parts.suffix);
                    parts.body.as_ref()
                }
                Next::Suffix(suffix) => {
                    cursor.next = Next::End;
                    suffix
                }
                Next::End => rest,
            }
        } else {
            rest
        };
        // SAFETY: the positive prefix is capped by the step's bound on MAX.
        unsafe { buffer::raw::Chunk::new(bytes) }
    }
}
