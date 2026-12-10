use std::{mem::MaybeUninit, num, ptr};

use crate::{
    buffer,
    buffer::{
        pool,
        pool::owners,
        resident,
        resident::staging::{Mode, Plan, Pool, reserve},
        write::{
            self, consume,
            consume::{Consume, scope::Prefix},
        },
    },
    mem::rc,
};

/// One connection's bounded incremental receive owner.
#[repr(C)]
pub struct Buf<'d> {
    backing: State<'d>,
    head: u32,
    pub(in crate::buffer::resident::staging) pool: Pool<'d>,
}

impl<'d> TryFrom<&Pool<'d>> for Buf<'d> {
    type Error = rc::Error;

    fn try_from(pool: &Pool<'d>) -> Result<Self, Self::Error> {
        Ok(Self {
            pool: pool.try_clone()?,
            backing: State::Empty,
            head: 0,
        })
    }
}

impl<'d> Buf<'d> {
    pub(in crate::buffer) fn backing(&self) -> &State<'d> {
        &self.backing
    }

    pub const fn plan(&self) -> Plan {
        self.pool.plan()
    }

    pub fn is_empty(&self) -> bool {
        self.remaining() == 0
    }

    /// Writable bytes remaining in the acquired backing.
    pub fn spare(&self) -> usize {
        self.backing.capacity() - self.remaining()
    }

    pub fn clear(&mut self) {
        self.backing = State::Empty;
        self.head = 0;
    }

    pub fn try_reserve(&mut self, target: usize) -> Result<(), reserve::Error> {
        if target <= self.backing.capacity() {
            return Ok(());
        }
        consume::Error::check(target, self.plan().ceiling().get() as usize)
            .map_err(reserve::Error::Capacity)?;
        let target = num::NonZero::<u32>::MIN.saturating_add(target as u32 - 1);
        self.try_stage(target)
    }

    pub fn try_grow(&mut self) -> Result<(), reserve::Error> {
        let len = self.remaining();
        if len < self.backing.capacity() {
            return Ok(());
        }
        consume::Error::check(1, self.plan().ceiling().get() as usize - len)
            .map_err(reserve::Error::Capacity)?;
        let target = self.pool.growth::<true>(
            num::NonZero::<u32>::MIN.saturating_add(len as u32),
            len as u32,
        );
        self.try_stage(target)
    }

    fn try_stage(&mut self, target: num::NonZero<u32>) -> Result<(), reserve::Error> {
        let result = Reserve {
            buf: &mut *self,
            target,
            source: owners::Measured::slice(&[][..]),
        }
        .try_commit::<false>();
        if matches!(
            result,
            Err(reserve::Error::Resident(resident::AllocError::Budget(_)))
        ) && self.is_empty()
        {
            self.clear();
        }
        result
    }
}

pub(in crate::buffer) struct Reserve<T, S> {
    pub(in crate::buffer::resident::staging) buf: T,
    pub(in crate::buffer::resident::staging) target: num::NonZero<u32>,
    pub(in crate::buffer::resident::staging) source: S,
}

impl<T, S> Reserve<T, S> {
    pub(in crate::buffer) fn into_parts(self) -> (T, num::NonZero<u32>, S) {
        (self.buf, self.target, self.source)
    }
}

impl<I: buffer::raw::Transfer> Reserve<&mut Buf<'_>, owners::Measured<I>> {
    fn try_commit<const APPEND: bool>(self) -> Result<(), reserve::Error> {
        let Self {
            buf,
            target,
            source: src,
        } = self;
        let warm = matches!(&buf.backing, State::Warm(_));
        match &mut buf.backing {
            State::Warm(cursor) | State::Accounted(cursor) => {
                let source = if APPEND {
                    match pool::raw::try_extend(
                        (&mut *cursor, &mut buf.head),
                        warm.then_some(buf.pool.warm()),
                        &src,
                    ) {
                        Ok(()) => return Ok(()),
                        Err(source) => Some(source),
                    }
                } else {
                    None
                };
                let target = buf.pool.growth::<APPEND>(target, cursor.capacity().get());
                let failure = |error| match source {
                    Some(source) => reserve::Error::Spill { source, error },
                    None => reserve::Error::Resident(error),
                };
                if !warm
                    && owners::Accounts::try_grow(Reserve {
                        buf: (&mut *cursor, &mut buf.head),
                        target,
                        source: &src,
                    })
                    .map_err(failure)?
                {
                    return Ok(());
                }
                let next = State::try_fresh(Reserve {
                    buf: &buf.pool,
                    target,
                    source: (buf.as_ref(), src),
                })
                .map_err(failure)?;
                buf.backing = next;
                buf.head = 0;
                Ok(())
            }
            State::Local(snapshot) => {
                let result = if APPEND {
                    snapshot.try_staged(&mut buf.head, target, src, &buf.pool)
                } else {
                    buffer::raw::Window::try_reserve(Reserve {
                        buf: (snapshot, &mut buf.head),
                        target,
                        source: (),
                    })
                };
                result
                    .map_err(resident::AllocError::from)
                    .map_err(reserve::Error::Resident)?;
                Ok(())
            }
            State::Cold(seed) => {
                let next = buffer::raw::Window::from_staged(Reserve {
                    buf: *seed,
                    target: buf.pool.growth::<APPEND>(target, 0),
                    source: (&[][..], src),
                })
                .map_err(resident::AllocError::from)
                .map_err(reserve::Error::Resident)?;
                buf.backing = State::Local(next);
                Ok(())
            }
            State::Empty => {
                let next = if target <= buf.pool.plan().warm()
                    && let Some(cursor) = buf.pool.warm().staged(&src)
                {
                    State::Warm(cursor)
                } else {
                    State::try_fresh(Reserve {
                        buf: &buf.pool,
                        target: buf.pool.growth::<APPEND>(target, 0),
                        source: (&[][..], src),
                    })
                    .map_err(reserve::Error::Resident)?
                };
                buf.backing = next;
                Ok(())
            }
        }
    }
}

impl write::Sink for Buf<'_> {
    type Error = reserve::Error;

    fn write_slice(&mut self, bytes: &[u8]) -> Result<(), Self::Error> {
        let len = self.remaining();
        consume::Error::check(bytes.len(), self.plan().ceiling().get() as usize - len)
            .map_err(reserve::Error::Capacity)?;
        self.append(owners::Measured::slice(bytes), len)
    }

    fn write_slices<const N: usize>(&mut self, slices: [&[u8]; N]) -> Result<(), Self::Error> {
        let len = self.remaining();
        let source =
            owners::Measured::try_slices(slices, self.plan().ceiling().get() as usize - len)
                .map_err(reserve::Error::Capacity)?;
        self.append(source, len)
    }
}

impl Buf<'_> {
    fn append<I: buffer::raw::Transfer>(
        &mut self,
        source: owners::Measured<I>,
        len: usize,
    ) -> Result<(), reserve::Error> {
        let Some(add) = num::NonZero::new(source.len()) else {
            return Ok(());
        };
        Reserve {
            buf: self,
            target: num::NonZero::<u32>::MIN.saturating_add((add.get() + len - 1) as u32),
            source,
        }
        .try_commit::<true>()
    }
}

impl buffer::Residency for Buf<'_> {
    fn resident(&self) -> usize {
        self.backing.capacity()
    }
}

// SAFETY: each backing retains its physical prefix; advance never moves the cursor past it.
unsafe impl buffer::raw::Prefix for Buf<'_> {
    fn prefix(&self) -> (*mut MaybeUninit<u8>, u32) {
        match &self.backing {
            State::Empty | State::Cold(_) => (ptr::NonNull::dangling().as_ptr(), 0),
            State::Warm(cursor) | State::Accounted(cursor) => buffer::raw::Prefix::prefix(cursor),
            State::Local(state) => buffer::raw::Prefix::prefix(state),
        }
    }

    fn start(&self) -> u32 {
        self.head
    }
}

impl AsRef<[u8]> for Buf<'_> {
    fn as_ref(&self) -> &[u8] {
        buffer::raw::Prefix::as_slice(self)
    }
}

impl Consume for Buf<'_> {
    fn remaining(&self) -> usize {
        (self.backing.len() - self.head) as usize
    }

    fn try_consume(&mut self, amount: usize) -> Result<(), consume::Error> {
        let len = self.remaining();
        consume::Error::check(amount, len)?;
        self.advance::<true>(amount as u32, len as u32);
        Ok(())
    }

    fn consume_max(&mut self, max: usize) -> usize {
        let len = self.remaining();
        let amount = max.min(len);
        self.advance::<true>(amount as u32, len as u32);
        amount
    }
}

impl Buf<'_> {
    fn advance<const MEASURED: bool>(&mut self, amount: u32, len: u32) {
        if amount == 0 {
            return;
        }
        let head = self.head + amount;
        if let State::Local(state) = &self.backing
            && if MEASURED {
                amount == len
            } else {
                head == state.len()
            }
        {
            self.backing = State::Cold(state.buf.get().seed());
            self.head = 0;
        } else {
            self.head = head;
        }
    }
}

// SAFETY: Buf retains the source and cursor validated by this exclusive branded prefix.
unsafe impl buffer::raw::Consume for Buf<'_> {
    fn consume<const MAX: u32>(prefix: buffer::raw::Input<&mut Self, Prefix<MAX>>) {
        let (source, prefix) = prefix.into_parts();
        source.advance::<false>(prefix.count().get(), 0);
    }
}

const _: () = {
    assert!(size_of::<Reserve<&'static mut Buf<'static>, ()>>() == size_of::<usize>() * 2);
    assert!(size_of::<Option<Reserve<&'static mut Buf<'static>, ()>>>() == size_of::<usize>() * 2);
    assert!(
        size_of::<Reserve<&'static mut Buf<'static>, &'static [u8]>>() == size_of::<usize>() * 4
    );
    assert!(size_of::<Buf<'static>>() == size_of::<usize>() * 5);
    assert!(size_of::<Option<Buf<'static>>>() == size_of::<Buf<'static>>());
    assert!(std::mem::offset_of!(Buf<'static>, backing) == 0);
    assert!(std::mem::offset_of!(Buf<'static>, pool) == 4 * size_of::<usize>());
};

pub(in crate::buffer) enum State<'d> {
    Empty,
    Cold(resident::Budget<'d>),
    Warm(pool::Span<owners::Resident<'d>>),
    Local(buffer::raw::Window<resident::Budget<'d>, { u32::MAX as usize }>),
    Accounted(pool::Span<owners::Resident<'d>>),
}

impl<'d> State<'d> {
    fn try_fresh<I: buffer::raw::Transfer>(
        reserve: Reserve<&Pool<'d>, (&[u8], owners::Measured<I>)>,
    ) -> Result<Self, resident::AllocError> {
        match reserve.buf.mode() {
            Mode::Local => {
                let (pool, target, source) = reserve.into_parts();
                let state = buffer::raw::Window::from_staged(Reserve {
                    buf: pool.budget(),
                    target,
                    source,
                })?;
                Ok(Self::Local(state))
            }
            Mode::Accounted => {
                let cursor = pool::Span::try_staged(reserve)?;
                Ok(Self::Accounted(cursor))
            }
        }
    }
}

impl State<'_> {
    fn len(&self) -> u32 {
        match self {
            Self::Empty | Self::Cold(_) => 0,
            Self::Warm(cursor) | Self::Accounted(cursor) => cursor.len() as u32,
            Self::Local(state) => state.len(),
        }
    }

    fn capacity(&self) -> usize {
        match self {
            Self::Empty | Self::Cold(_) => 0,
            Self::Warm(cursor) | Self::Accounted(cursor) => cursor.capacity().get() as usize,
            Self::Local(state) => state.capacity().get() as usize,
        }
    }
}

const _: () = {
    assert!(size_of::<State<'static>>() == 3 * size_of::<usize>());
};
