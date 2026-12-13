use crate::{base::Either, buffer};

// SAFETY: the exclusive borrow delegates every observation and transition to
// the same exact cursor while preventing independent advancement of its state.
unsafe impl<'data, C: buffer::raw::Scatter<'data> + ?Sized> buffer::raw::Scatter<'data> for &mut C {
    fn remaining(&self) -> usize {
        C::remaining(self)
    }

    fn advance<const MAX: usize>(
        step: super::Step<'_, 'data, Self, MAX>,
    ) -> buffer::raw::Chunk<'data, MAX> {
        C::advance(super::Step {
            cursor: *step.cursor,
            cap: step.cap,
            data: step.data,
        })
    }
}

// SAFETY: the active variant retains one complete cursor unchanged. Each
// operation forwards the same exact remaining-byte proof to that cursor.
unsafe impl<'a, L, R> buffer::raw::Scatter<'a> for Either<L, R>
where
    L: buffer::raw::Scatter<'a>,
    R: buffer::raw::Scatter<'a>,
{
    fn remaining(&self) -> usize {
        match self {
            Self::Left(cursor) => cursor.remaining(),
            Self::Right(cursor) => cursor.remaining(),
        }
    }

    fn advance<const MAX: usize>(
        step: super::Step<'_, 'a, Self, MAX>,
    ) -> buffer::raw::Chunk<'a, MAX> {
        let super::Step { cursor, cap, data } = step;
        match cursor {
            Self::Left(cursor) => L::advance(super::Step { cursor, cap, data }),
            Self::Right(cursor) => R::advance(super::Step { cursor, cap, data }),
        }
    }
}

const _: [(); 3 * size_of::<usize>()] = [(); size_of::<Either<&[u8], &[u8]>>()];
