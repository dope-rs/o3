use crate::{
    alloc,
    base::num::bounded,
    buffer::{
        pool::{
            self, owners,
            pattern::{
                Bound, Template,
                sealed::{append, field::Field},
            },
            state,
        },
        write::{self, Commit, SpareExt as _, consume},
    },
};
use std::{marker::PhantomData, num::NonZero, slice};

#[repr(transparent)]
pub struct Slot<T, B, const H: usize = 0, const TAIL: usize = 0>(T, PhantomData<fn(B) -> B>);

type Fixed<const S: usize, const C: usize> = owners::Plain<pool::Fixed<S, C>>;
type Span<const S: usize, const C: usize, P = state::Uninit> =
    pool::Span<Fixed<S, C>, pool::Owned, P>;

impl<const S: usize, const C: usize, const MIN: u32, const MAX: u32, const H: usize, const T: usize>
    Slot<Span<S, C>, bounded::raw::U32<MIN, MAX>, H, T>
{
    pub fn claim(pool: &pool::Pool<state::Uninit, Fixed<S, C>>) -> Option<Self> {
        const { assert!(H + T + 1 == MIN as usize && MIN <= MAX && MAX as usize <= C) };
        Some(Self(pool.acquire()?, PhantomData))
    }

    pub fn body(
        &mut self,
        limit: bounded::raw::U32<MIN, MAX>,
    ) -> write::raw::Slice<'_, &mut u32, u32> {
        let base = owners::raw::Ptr::data(&self.0);
        self.0.len = 0;
        unsafe {
            let out =
                slice::from_raw_parts_mut(base.as_ptr().add(H).cast(), limit.into_usize() - H - T);
            write::raw::Slice::from_parts(out, &mut self.0.len)
        }
    }

    pub fn nonempty(self) -> Option<Slot<Span<S, C>, bounded::raw::NonZeroU32<MIN, MAX>, H, T>> {
        NonZero::new(self.0.len)?;
        Some(Slot(self.0, PhantomData))
    }
}

impl<const S: usize, const C: usize, const MIN: u32, const MAX: u32, const H: usize, const T: usize>
    Slot<Span<S, C>, bounded::raw::NonZeroU32<MIN, MAX>, H, T>
{
    pub fn finish(
        mut self,
        head: [u8; H],
        tail: [u8; T],
    ) -> Slot<Span<S, C, pool::Frozen>, bounded::raw::U32<MIN, MAX>> {
        let base = owners::raw::Ptr::data(&self.0);
        unsafe {
            base.cast::<[u8; H]>().write(head);
            base.add(H + self.0.len()).cast::<[u8; T]>().write(tail);
        }
        self.0.len += (H + T) as u32;
        Slot(self.0.freeze(), PhantomData)
    }
}

impl<const S: usize, const C: usize, const MIN: u32, const MAX: u32>
    Slot<Span<S, C, pool::Frozen>, bounded::raw::U32<MIN, MAX>>
{
    pub const fn extent(&self) -> bounded::raw::U32<MIN, MAX> {
        unsafe { bounded::raw::U32::from_proven(self.0.len) }
    }

    pub fn as_span(&self) -> &Span<S, C, pool::Frozen> {
        &self.0
    }

    pub fn into_span(self) -> Span<S, C, pool::Frozen> {
        self.0
    }
}

const _: () = assert!(
    size_of::<Slot<Span<1, 8, pool::Frozen>, bounded::raw::U32<3, 8>>>() == 2 * size_of::<usize>()
);

impl<B: Bound> Slot<pool::Layout, B> {
    pub fn try_new(layout: pool::Layout) -> Result<Self, consume::Error> {
        consume::Error::check(B::MAX, layout.capacity().get() as usize)?;
        Ok(Self(layout, PhantomData))
    }

    pub fn try_pool(self) -> Result<Slot<pool::Pool, B>, alloc::Exhausted> {
        Ok(Slot(pool::Pool::try_from(self.0)?, PhantomData))
    }
}

impl<B> Slot<pool::Pool, B> {
    pub fn available(&self) -> usize {
        self.0.available()
    }

    pub fn acquire(&self) -> Option<Slot<pool::Span, B>> {
        Some(Slot(self.0.acquire()?, PhantomData))
    }
}

impl<B> Slot<pool::Span, B> {
    pub fn erase<T: Bound>(self) -> Slot<pool::Span, T> {
        const { assert!(T::MAX == 0) };
        Slot(self.0, PhantomData)
    }

    pub fn into_span(self) -> pool::Span {
        self.0
    }
}

impl<B: Bound> Slot<pool::Span, B> {
    pub fn try_write<R: Template, A: Bound, P, const N: usize>(
        self,
        items: [P; N],
        mut encode: impl FnMut(P, Field<'_, '_, A>),
    ) -> Result<pool::Span, (pool::Span, [P; N])> {
        let mut span = self.0;
        if const {
            R::PREFIX
                .len()
                .saturating_add(4)
                .saturating_add(R::BEFORE.len())
                .saturating_add(A::MAX)
                .saturating_add(R::AFTER.len())
                .saturating_add(R::SUFFIX.len())
                .saturating_mul(N)
                .saturating_add(R::TRAILER.len())
                > B::MAX
        } {
            return Err((span, items));
        }
        let mut out = span.spare();
        for item in items {
            append(&mut out, R::PREFIX);
            let mut head = unsafe { write::raw::Header::new(&mut out) };
            let mut body = head.spare();
            append(&mut body, R::BEFORE);
            encode(item, Field(&mut body, PhantomData));
            append(&mut body, R::AFTER);
            let length = (body.len() as u32 + 4).to_be_bytes();
            Commit::commit(body);
            head.commit(length);
            append(&mut out, R::SUFFIX);
        }
        append(&mut out, R::TRAILER);
        Commit::commit(out);
        Ok(span)
    }
}
