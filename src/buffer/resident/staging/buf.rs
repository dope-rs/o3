use std::{mem::MaybeUninit, num};

use crate::{
    buffer,
    buffer::{
        bytes::window,
        hold, pool,
        pool::owners,
        resident,
        resident::staging::{Mode, Plan, Pool, reserve},
        storage::{self, regions},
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
        let target = self.growth(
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

    fn growth(&self, target: num::NonZero<u32>, current: u32) -> num::NonZero<u32> {
        let plan = self.pool.plan();
        let warm = plan.warm();
        let current = num::NonZero::new(current).map_or(warm, |current| warm.max(current));
        window::Capacity::from(current)
            .grow_to(target.into(), plan.ceiling().into())
            .nonzero()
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
                    match pool::Span::try_extend(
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
                    window::State::try_staged(Reserve {
                        buf: (snapshot, &mut buf.head),
                        target,
                        source: src,
                    })
                } else {
                    window::State::try_reserve(Reserve {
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
                let next = window::State::from_staged(Reserve {
                    buf: *seed,
                    target,
                    source: (&[][..], src),
                })
                .map_err(resident::AllocError::from)
                .map_err(reserve::Error::Resident)?;
                buf.backing = State::Local(next);
                Ok(())
            }
            State::Empty => {
                let next = if target <= buf.pool.plan().warm()
                    && let Some(cursor) = pool::Pool::staged(Reserve {
                        buf: buf.pool.warm(),
                        target,
                        source: &src,
                    }) {
                    State::Warm(cursor)
                } else {
                    State::try_fresh(Reserve {
                        buf: &buf.pool,
                        target,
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
        let target = self.growth(
            num::NonZero::<u32>::MIN.saturating_add((add.get() + len - 1) as u32),
            self.backing.capacity() as u32,
        );
        Reserve {
            buf: self,
            target,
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

impl AsRef<[u8]> for Buf<'_> {
    fn as_ref(&self) -> &[u8] {
        let bytes = match &self.backing {
            State::Empty | State::Cold(_) => return &[],
            State::Warm(cursor) | State::Accounted(cursor) => cursor.as_slice(),
            State::Local(state) => state.as_slice(),
        };
        // SAFETY: each live backing retains its initialized prefix and bounded suffix cursor.
        unsafe { bytes.get_unchecked(self.head as usize..) }
    }
}

impl Consume for Buf<'_> {
    fn remaining(&self) -> usize {
        self.backing.len() - self.head as usize
    }

    fn try_consume(&mut self, amount: usize) -> Result<(), consume::Error> {
        buffer::raw::Input::try_new(self, amount).map(Self::advance)
    }

    fn consume_max(&mut self, max: usize) -> usize {
        let selected = buffer::raw::Input::new(self, max);
        let amount = *selected.as_parts().1;
        Self::advance(selected);
        amount
    }
}

impl Buf<'_> {
    fn advance(prefix: buffer::raw::Input<&mut Self, usize>) {
        let (buf, amount) = prefix.into_parts();
        if amount == 0 {
            return;
        }
        buf.head += amount as u32;
        if let State::Local(state) = &buf.backing
            && buf.head == state.len()
        {
            buf.backing = State::Cold(state.seed());
            buf.head = 0;
        }
    }
}

// SAFETY: Buf retains the source and cursor validated by this exclusive branded prefix.
unsafe impl buffer::raw::Consume for Buf<'_> {
    fn consume<const MAX: u32>(prefix: buffer::raw::Input<&mut Self, Prefix<MAX>>) {
        Self::advance(buffer::raw::Input::from(prefix));
    }
}

// SAFETY: This immutable view retains the same backing range or copies its exact bytes.
// Successful retention writes the original place once; decline and errors leave it untouched.
unsafe impl<'d> hold::raw::Retain<'d> for Buf<'d> {
    fn try_retain<
        T: From<storage::Shared<hold::Owner<'d>>> + From<storage::Owned<resident::Budget<'d>>>,
    >(
        view: buffer::View<'_, Self>,
        budget: &resident::Budget<'d>,
        place: &mut MaybeUninit<T>,
    ) -> Result<(), hold::Error> {
        if Buf::try_owner(&view, budget, (), place)? {
            return Ok(());
        }
        Self::try_copy(view, budget, place)
    }

    fn try_share<T: From<storage::Shared<hold::Owner<'d>>>>(
        view: buffer::View<'_, Self>,
        budget: &resident::Budget<'d>,
        limit: usize,
        place: &mut MaybeUninit<T>,
    ) -> Result<bool, hold::Error> {
        Ok(Buf::try_owner(&view, budget, resident::Cap(limit), place)?)
    }
}

impl<'d> Buf<'d> {
    fn try_owner<A: resident::Admission, T: From<storage::Shared<hold::Owner<'d>>>>(
        plan: &buffer::View<'_, Self>,
        budget: &resident::Budget<'d>,
        gate: A,
        place: &mut MaybeUninit<T>,
    ) -> Result<bool, resident::AllocError> {
        use buffer::raw::Retain as _;
        use resident::Backing as _;

        if plan.is_empty() {
            place.write(T::from(storage::Shared::<hold::Owner<'d>>::EMPTY));
            return Ok(true);
        }
        let owner = match &plan.source.backing {
            State::Empty | State::Cold(_) => {
                place.write(T::from(storage::Shared::<hold::Owner<'d>>::EMPTY));
                return Ok(true);
            }
            State::Warm(cursor) | State::Accounted(cursor) => {
                let Some(owner) = owners::Account::try_bind(cursor, budget, gate)? else {
                    return Ok(false);
                };
                resident::Kind::Accounted(owner)
            }
            State::Local(state) => {
                let extra = state
                    .buf
                    .additional(*budget, state.capacity().get() as usize);
                if gate.check(*budget, extra).is_break() {
                    return Ok(false);
                }
                let owner = state
                    .buf
                    .try_retain()
                    .map_err(resident::AllocError::Retain)?;
                resident::Kind::Resident(owner)
            }
        };
        let owner = hold::Owner(hold::Backing::Shared(resident::State(owner)));
        // SAFETY: the admitted owner retains this exact initialized selection.
        let owner = unsafe { regions::Extent::from_bytes(plan.as_slice()).bind(owner) };
        place.write(T::from(owner));
        Ok(true)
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

enum State<'d> {
    Empty,
    Cold(resident::Budget<'d>),
    Warm(pool::Span<owners::Resident<'d>>),
    Local(window::State<resident::Budget<'d>, { u32::MAX as usize }>),
    Accounted(pool::Span<owners::Resident<'d>>),
}

impl<'d> State<'d> {
    fn try_fresh<I: buffer::raw::Transfer>(
        reserve: Reserve<&Pool<'d>, (&[u8], owners::Measured<I>)>,
    ) -> Result<Self, resident::AllocError> {
        match reserve.buf.mode() {
            Mode::Local => {
                let (pool, target, source) = reserve.into_parts();
                let state = window::State::from_staged(Reserve {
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
    fn len(&self) -> usize {
        match self {
            Self::Empty | Self::Cold(_) => 0,
            Self::Warm(cursor) | Self::Accounted(cursor) => cursor.len(),
            Self::Local(state) => state.len() as usize,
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
