use std::num::NonZero;

use crate::buffer::segments::scatter::sealed::{Bound, MAX, Overflow};
use crate::{
    alloc,
    buffer::{
        self,
        segments::{self, scatter},
        storage,
    },
    mem::Rejected,
};

/// The unread prefix followed by its body cursor.
pub struct Pair<'a, C> {
    prefix: &'a [u8],
    body: C,
}

const _: () = assert!(size_of::<Pair<'static, &'static [u8]>>() == 4 * size_of::<usize>());

impl<'a, C: buffer::raw::Scatter<'a>> Pair<'a, C> {
    pub fn try_new(
        prefix: &'a [u8],
        body: C,
    ) -> Result<Self, Rejected<(&'a [u8], C), alloc::Overflow>> {
        if prefix.len().checked_add(body.remaining()).is_none() {
            return Err(Rejected::new((prefix, body), alloc::Overflow));
        }
        Ok(Self { prefix, body })
    }
}

// SAFETY: each positive step debits only the current member. Its immutable
// bytes survive subsequent advances, and the admitted sum only decreases.
unsafe impl<'a, C: buffer::raw::Scatter<'a>> buffer::raw::Scatter<'a> for Pair<'a, C> {
    fn remaining(&self) -> usize {
        self.prefix.len() + self.body.remaining()
    }

    fn seek(mut self, offset: usize) -> Option<Self> {
        if let Some(suffix) = self.prefix.get(offset..) {
            self.prefix = suffix;
        } else {
            self.body = self.body.seek(offset - self.prefix.len())?;
            self.prefix = &[];
        }
        Some(self)
    }

    fn advance<const MAX: usize>(
        step: scatter::raw::Step<'_, 'a, Self, MAX>,
    ) -> buffer::raw::Chunk<'a, MAX> {
        let (pair, cap) = step.into_parts();
        if let Some(left) = NonZero::new(pair.prefix.len()) {
            // SAFETY: the smaller grant fits both the current slice and MAX.
            buffer::raw::Scatter::advance(unsafe {
                scatter::raw::Step::new(&mut pair.prefix, cap.min(left))
            })
        } else {
            // SAFETY: the entire admitted suffix is now in the body.
            C::advance(unsafe { scatter::raw::Step::new(&mut pair.body, cap) })
        }
    }
}

const _: () = assert!(MAX <= isize::MAX as usize);

pub trait Member: super::Sealed + Sized {
    type Held: From<Self>;
    type Cursor<'a>: buffer::raw::Scatter<'a>
    where
        Self: 'a;

    fn extent(&self) -> usize;
    fn restore(tail: Tail<Self>) -> Self;
    fn pair<'a>(
        tail: &'a Tail<Self>,
        prefix: &'a [u8],
        offset: usize,
    ) -> Option<Pair<'a, Self::Cursor<'a>>>;
}

pub struct Tail<B: Member>(B::Held);

impl<B: Member> Tail<B> {
    pub fn try_new(body: B) -> Result<(Self, Bound), Rejected<B, Overflow>> {
        match Bound::try_usize(body.extent()) {
            Ok(count) => Ok((Self(body.into()), count)),
            Err(cause) => Err(Rejected::new(body, cause)),
        }
    }

    pub const fn get(&self) -> &B::Held {
        &self.0
    }
}

impl<O> Member for storage::Shared<O> {
    type Held = Self;
    type Cursor<'a>
        = &'a [u8]
    where
        Self: 'a;

    fn extent(&self) -> usize {
        self.as_ref().len()
    }

    fn restore(tail: Tail<Self>) -> Self {
        tail.0
    }

    fn pair<'a>(
        tail: &'a Tail<Self>,
        prefix: &'a [u8],
        offset: usize,
    ) -> Option<Pair<'a, Self::Cursor<'a>>> {
        Some(Pair {
            prefix,
            body: tail.0.as_ref().get(offset..)?,
        })
    }
}

impl<'d, I: Copy, R: Copy> Member for segments::raw::Data<'d, I, R> {
    type Held = scatter::raw::Retained<'d, I, R>;
    type Cursor<'a>
        = segments::raw::Cursor<'a, 'd, R>
    where
        Self: 'a;

    fn extent(&self) -> usize {
        self.len().get()
    }

    fn restore(tail: Tail<Self>) -> Self {
        tail.0.into_inner()
    }

    fn pair<'a>(
        tail: &'a Tail<Self>,
        prefix: &'a [u8],
        offset: usize,
    ) -> Option<Pair<'a, Self::Cursor<'a>>> {
        Some(Pair {
            prefix,
            body: tail.0.cursor(offset)?,
        })
    }
}
